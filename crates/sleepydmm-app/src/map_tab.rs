//! An open map: its document, camera, chunk cache and the egui meshes built from it.
//!
//! Input follows StrongDMM (`canvas/control.go`, `canvas_camera.go`): the middle mouse button, or
//! Space with the left button, pans; each wheel notch zooms by √2 around the mouse; Ctrl+Up/Down
//! change the z-level. The left button is left for tools.
//!
//! The map is drawn on its own egui layer with a pan/zoom transform, so the cached meshes are
//! added as they are each frame instead of being copied and transformed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Id, Key, KeyboardShortcut, LayerId, Mesh, Modifiers, PointerButton, Pos2, Rect,
    Sense, Shape, Stroke, StrokeKind, Vec2, emath::TSTransform,
};
use sleepydmm_core::Document;
use sleepydmm_core::view::{
    self, Camera, ChunkCache, ChunkId, Point, Visibility, map_world_size, tile_at,
};

use crate::env_state::{EnvState, file_name};

/// Time per frame spent building chunks; the rest is built over the next frames.
const BUILD_BUDGET: Duration = Duration::from_millis(12);
/// Darkens the z-levels drawn below the current one, as StrongDMM's multi-Z rendering.
const MULTI_Z_SHADOW: Color32 = Color32::from_black_alpha(89);
const BACKGROUND: Color32 = Color32::from_rgb(24, 24, 30);
/// Wheel distance in points that counts as one notch, for trackpads and smooth wheels.
const POINTS_PER_NOTCH: f32 = 50.0;

static NEXT_TAB: AtomicU64 = AtomicU64::new(0);

pub struct MapTab {
    id: u64,
    pub doc: Document,
    pub camera: Camera,
    pub z: i32,
    chunks: ChunkCache,
    /// Meshes of each chunk seen so far, with the chunk version they were built from.
    meshes: HashMap<ChunkId, (u64, Vec<Arc<Mesh>>)>,
    needs_fit: bool,
    /// Wheel movement not yet turned into zoom steps.
    wheel: f32,
    /// The tile under the mouse.
    pub hovered: Option<(i32, i32)>,
    /// Chunks in view are still being built.
    pub building: bool,
    /// Quads drawn in the last frame.
    pub quads_drawn: usize,
    /// The view rectangle (screen) of the last frame.
    pub view_rect: Rect,
}

impl MapTab {
    pub fn new(doc: Document) -> MapTab {
        let chunks = ChunkCache::new(doc.map().size());
        MapTab {
            id: NEXT_TAB.fetch_add(1, Ordering::Relaxed),
            doc,
            camera: Camera::default(),
            z: 1,
            chunks,
            meshes: HashMap::new(),
            needs_fit: true,
            wheel: 0.0,
            hovered: None,
            building: true,
            quads_drawn: 0,
            view_rect: Rect::NOTHING,
        }
    }

    /// Unique for the run of the program.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn path(&self) -> Option<&Path> {
        self.doc.path()
    }

    pub fn title(&self) -> String {
        let name = self
            .path()
            .map(file_name)
            .unwrap_or_else(|| "untitled".to_owned());
        if self.doc.is_modified() {
            format!("{name}*")
        } else {
            name
        }
    }

    pub fn is_same_file(&self, path: &Path) -> bool {
        let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
        self.path()
            .is_some_and(|own| canonical(own) == canonical(path))
    }

    pub fn z_levels(&self) -> i32 {
        self.doc.map().size().z
    }

    pub fn set_z(&mut self, z: i32) {
        self.z = z.clamp(1, self.z_levels());
    }

    pub fn zoom_to(&mut self, step: i32) {
        let center = to_point(self.view_rect.size() / 2.0);
        self.camera.zoom_at(center, step - self.camera.step());
    }

    /// Shows the map view and its status bar in the rest of `ui`.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &Visibility,
        multi_z: bool,
    ) {
        egui::Panel::bottom(("status", self.id)).show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.canvas(ui, env, visibility, multi_z));
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let text = match self.hovered {
                Some((x, y)) => format!("X:{x:03} Y:{y:03}"),
                None => "out of bounds".to_owned(),
            };
            ui.monospace(text)
                .on_hover_text("Tile coordinates of the mouse");
            ui.separator();
            ui.monospace(format!("{:.0}%", self.camera.zoom() * 100.0))
                .on_hover_text("Zoom (mouse wheel)");
            if self.building {
                ui.separator();
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.z_levels() == 1 {
                    return;
                }
                let up = ui
                    .add_enabled(self.z < self.z_levels(), egui::Button::new("⏶"))
                    .on_hover_text("Next z-level (Ctrl+Up)");
                let down = ui
                    .add_enabled(self.z > 1, egui::Button::new("⏷"))
                    .on_hover_text("Previous z-level (Ctrl+Down)");
                ui.monospace(format!("Z:{}", self.z))
                    .on_hover_text("Current z-level");
                if up.clicked() {
                    self.set_z(self.z + 1);
                }
                if down.clicked() {
                    self.set_z(self.z - 1);
                }
            });
        });
    }

    fn canvas(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &Visibility,
        multi_z: bool,
    ) {
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        self.view_rect = rect;
        if self.needs_fit && rect.width() > 0.0 {
            self.camera
                .fit(to_point(rect.size()), self.doc.map().size());
            self.needs_fit = false;
        }
        self.handle_input(ui, &response, rect);

        let ctx = ui.ctx().clone();
        let view_size = to_point(rect.size());
        let visible = self.camera.visible_world(view_size);

        // Bring the chunks in view up to date, lower z-levels too if they're drawn.
        let first_z = if multi_z { 1 } else { self.z };
        let start = Instant::now();
        let mut building = false;
        for z in first_z..=self.z {
            let budget = BUILD_BUDGET.saturating_sub(start.elapsed());
            let EnvState {
                env: environment,
                looks,
                ..
            } = env;
            let result = self.chunks.update(
                self.doc.map(),
                z,
                visible,
                visibility,
                budget,
                &mut |prefab| looks.look(environment, prefab),
            );
            building |= result.pending;
        }
        self.building = building;
        if building {
            ctx.request_repaint();
        }
        env.sync_textures(&ctx);

        // Paint on a layer of our own, transformed from world to screen pixels.
        let transform = TSTransform::new(
            rect.min.to_vec2() + to_vec(self.camera.pan),
            self.camera.zoom(),
        );
        let layer = LayerId::new(egui::Order::Background, Id::unique(("map", self.id)));
        ctx.set_sublayer(ui.layer_id(), layer);
        ctx.set_transform_layer(layer, transform);
        ui.painter().rect_filled(rect, 0.0, BACKGROUND);
        // Set, not intersected: the layer painter's own clip rect is the screen in untransformed
        // coordinates, which would cut the map off at one screen's worth of world pixels.
        let mut painter = ctx.layer_painter(layer);
        painter.set_clip_rect(transform.inverse() * rect);
        let visible_rect = to_rect(visible);

        self.quads_drawn = 0;
        if multi_z && self.z > 1 {
            for z in 1..self.z {
                self.paint_level(&painter, env, z, visible);
            }
            painter.rect_filled(visible_rect, 0.0, MULTI_Z_SHADOW);
        }
        self.paint_level(&painter, env, self.z, visible);

        // Map border and hovered tile, one screen pixel wide.
        let pixel = 1.0 / self.camera.zoom();
        let world = map_world_size(self.doc.map().size());
        painter.rect_stroke(
            Rect::from_min_size(Pos2::ZERO, Vec2::new(world.x, world.y)),
            0.0,
            Stroke::new(pixel, Color32::from_gray(90)),
            StrokeKind::Outside,
        );
        if let Some((x, y)) = self.hovered {
            let tile = to_rect(view::tile_rect(x, y, self.doc.map().size()));
            painter.rect_filled(tile, 0.0, Color32::from_white_alpha(24));
            painter.rect_stroke(
                tile,
                0.0,
                Stroke::new(pixel, Color32::WHITE),
                StrokeKind::Inside,
            );
        }
    }

    fn paint_level(
        &mut self,
        painter: &egui::Painter,
        env: &EnvState,
        z: i32,
        visible: view::Rect,
    ) {
        for (id, chunk) in self.chunks.visible(z, visible) {
            let entry = self.meshes.entry(id).or_insert((0, Vec::new()));
            if entry.0 != chunk.version {
                *entry = (chunk.version, chunk_meshes(env, &chunk.quads));
            }
            for mesh in &entry.1 {
                painter.add(Shape::Mesh(mesh.clone()));
            }
            self.quads_drawn += chunk.quads.len();
        }
    }

    fn handle_input(&mut self, ui: &egui::Ui, response: &egui::Response, rect: Rect) {
        let space = ui.input(|i| i.key_down(Key::Space));
        if response.dragged_by(PointerButton::Middle)
            || (space && response.dragged_by(PointerButton::Primary))
        {
            self.camera.pan_by(to_point(response.drag_delta()));
        }

        self.hovered = None;
        if let Some(pointer) = response.hover_pos() {
            let local = to_point(pointer - rect.min);
            // Wheel notches, whatever unit the device reports.
            let wheel: f32 = ui.input(|i| {
                i.events
                    .iter()
                    .map(|event| match event {
                        egui::Event::MouseWheel { unit, delta, .. } => match unit {
                            egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                                delta.y * POINTS_PER_NOTCH
                            }
                            egui::MouseWheelUnit::Point => delta.y,
                        },
                        _ => 0.0,
                    })
                    .sum()
            });
            self.wheel += wheel;
            let steps = (self.wheel / POINTS_PER_NOTCH).trunc();
            if steps != 0.0 {
                self.wheel -= steps * POINTS_PER_NOTCH;
                self.camera.zoom_at(local, steps as i32);
            }
            let world = self.camera.screen_to_world(local);
            self.hovered = tile_at(world, self.doc.map().size());
        } else {
            self.wheel = 0.0;
        }

        if !ui.ctx().egui_wants_keyboard_input() {
            let next = KeyboardShortcut::new(Modifiers::COMMAND, Key::ArrowUp);
            let previous = KeyboardShortcut::new(Modifiers::COMMAND, Key::ArrowDown);
            if ui.input_mut(|i| i.consume_shortcut(&next)) {
                self.set_z(self.z + 1);
            }
            if ui.input_mut(|i| i.consume_shortcut(&previous)) {
                self.set_z(self.z - 1);
            }
        }
    }
}

/// Meshes for a chunk's quads, in order; consecutive quads on the same atlas page share one.
fn chunk_meshes(env: &EnvState, quads: &[view::Quad]) -> Vec<Arc<Mesh>> {
    let mut meshes: Vec<Mesh> = Vec::new();
    let mut last_page = None;
    for quad in quads {
        if last_page != Some(quad.page) {
            meshes.push(Mesh::with_texture(env.texture(quad.page)));
            last_page = Some(quad.page);
        }
        let mesh = meshes.last_mut().expect("pushed above");
        let [u0, v0, u1, v1] = quad.uv;
        let [r, g, b, a] = quad.color;
        mesh.add_rect_with_uv(
            to_rect(quad.rect),
            Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)),
            Color32::from_rgba_unmultiplied(r, g, b, a),
        );
    }
    meshes.into_iter().map(Arc::new).collect()
}

fn to_point(v: Vec2) -> Point {
    Point::new(v.x, v.y)
}

fn to_vec(p: Point) -> Vec2 {
    Vec2::new(p.x, p.y)
}

fn to_rect(r: view::Rect) -> Rect {
    Rect::from_min_max(Pos2::new(r.min.x, r.min.y), Pos2::new(r.max.x, r.max.y))
}
