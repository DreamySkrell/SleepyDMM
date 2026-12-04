//! An open map: its document, camera, chunk cache and the egui meshes built from it.
//!
//! Input follows StrongDMM (`canvas/control.go`, `canvas_camera.go`): the middle mouse button, or
//! Space with the left button, pans; each wheel notch zooms by √2 around the mouse; Ctrl+Up/Down
//! change the z-level. The left button is for tools: pressing, dragging and releasing it drives
//! the selected tool (`sleepydmm_core::tools`), with Alt, Ctrl and Shift read as it goes. The
//! right button opens the tile menu (`tile_menu`).
//!
//! The map is drawn on its own egui layer with a pan/zoom transform, so the cached meshes are
//! added as they are each frame instead of being copied and transformed.

mod tile_menu;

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
use sleepydmm_core::clipboard::Clipboard;
use sleepydmm_core::map::{Changes, Coord3, EditError, Prefab};
use sleepydmm_core::search::Query;
use sleepydmm_core::selection::Selection;
use sleepydmm_core::tools::{AtomRef, Mark, Tool, ToolInput, ToolMods, ToolState};
use sleepydmm_core::view::{
    self, AtomFilter, Camera, ChunkCache, ChunkId, Point, Visibility, map_world_size, tile_at,
};

use crate::env_state::{EnvState, file_name};
use crate::panel_text::{POINTS_PER_NOTCH, wheel_points};

/// Time per frame spent building chunks; the rest is built over the next frames.
const BUILD_BUDGET: Duration = Duration::from_millis(12);
/// Darkens the z-levels drawn below the current one, as StrongDMM's multi-Z rendering.
const MULTI_Z_SHADOW: Color32 = Color32::from_black_alpha(89);
const BACKGROUND: Color32 = Color32::from_rgb(24, 24, 30);
/// StrongDMM's overlay colours (`overlay/color.go`).
const OVERLAY_FILL: Color32 = Color32::from_rgba_premultiplied(64, 64, 64, 64);
const GOLD: Color32 = Color32::from_rgb(255, 215, 0);
const ERASE_FILL: Color32 = Color32::from_rgba_premultiplied(64, 0, 0, 64);
const SELECT_FILL: Color32 = OVERLAY_FILL;
const SELECT_BORDER: Color32 = Color32::GREEN;
/// How long a tile flashes after a jump to it.
/// Drawn over the hovered atom's sprite and multiplied into it: half of it green (picking,
/// replacing, moving) or red (deleting), half the sprite as it is.
const PICK_TINT: Color32 = Color32::from_rgba_premultiplied(0, 128, 0, 128);
const ERASE_TINT: Color32 = Color32::from_rgba_premultiplied(128, 0, 0, 128);
/// Opacity of the selected prefab's ghost under Add and Fill.
const GHOST_OPACITY: f32 = 0.6;
const FLASH_TIME: Duration = Duration::from_millis(1200);
/// Darkens what is outside the focus.
const FOCUS_DIM: Color32 = Color32::from_black_alpha(170);

/// What the map view needs from the rest of the editor to run tools.
pub struct EditInput<'a> {
    pub visibility: &'a Visibility,
    pub multi_z: bool,
    /// The prefab Add, Fill and Replace place.
    pub prefab: Option<&'a Prefab>,
    /// The clipboard, shared by all maps.
    pub clipboard: Option<&'a Clipboard>,
}

/// What happened in the map view this frame that the rest of the editor acts on.
#[derive(Default)]
pub struct TabOutput {
    /// The atom Pick, Move or the tile menu picked.
    pub picked: Option<AtomRef>,
    pub error: Option<String>,
    /// Tiles copied or cut, for the clipboard.
    pub copied: Option<Clipboard>,
    /// The tool to switch to (Select, after pasting).
    pub tool: Option<Tool>,
    /// A search to run (tile menu).
    pub search: Option<Query>,
    /// A type to open Replace Base Type on.
    pub replace_base: Option<String>,
}

impl TabOutput {
    pub fn merge(&mut self, other: TabOutput) {
        self.picked = other.picked.or(self.picked.take());
        self.error = other.error.or(self.error.take());
        self.copied = other.copied.or(self.copied.take());
        self.tool = other.tool.or(self.tool.take());
        self.search = other.search.or(self.search.take());
        self.replace_base = other.replace_base.or(self.replace_base.take());
    }
}

/// Clipboard and selection actions (Edit menu, shortcuts, tile menu).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileAction {
    Copy,
    Cut,
    Paste,
    Delete,
    Deselect,
}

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
    /// The tile last under the mouse: what copy, paste and delete act on when the mouse is
    /// elsewhere (on a menu), as StrongDMM's `LastHoveredTile`.
    last_hovered: Option<(i32, i32)>,
    /// The tile whose menu is open.
    pub(crate) menu_tile: Option<Coord3>,
    /// A quick-edit field of the tile menu is being dragged (its edits are one undo step).
    pub(crate) quick_drag: bool,
    /// The mouse position in world pixels, when over the map view.
    hover_world: Option<Point>,
    /// The topmost visible atom under the mouse, and where it is drawn.
    pub hovered_atom: Option<(AtomRef, view::Quad)>,
    pub tools: ToolState,
    /// Chunks in view are still being built.
    pub building: bool,
    /// Quads drawn in the last frame.
    pub quads_drawn: usize,
    /// The view rectangle (screen) of the last frame.
    pub view_rect: Rect,
    /// A tile to flash, and when that started (StrongDMM's tile flick, after a jump to it).
    flash: Option<(Coord3, Instant)>,
    /// The tiles in focus: everything else is dimmed.
    focus_tiles: Option<Focus>,
}

/// Tiles in focus, and the runs of tiles outside them for a map of `size`, to dim.
struct Focus {
    tiles: Selection,
    size: Coord3,
    outside: Vec<(i32, i32, i32)>,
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
            last_hovered: None,
            menu_tile: None,
            quick_drag: false,
            hover_world: None,
            hovered_atom: None,
            tools: ToolState::default(),
            building: true,
            quads_drawn: 0,
            view_rect: Rect::NOTHING,
            flash: None,
            focus_tiles: None,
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

    pub fn set_tool(&mut self, tool: Tool) {
        self.tools.set_tool(&mut self.doc, tool);
    }

    pub fn undo(&mut self) {
        self.tools.end_stroke(&mut self.doc);
        if let Some(changes) = self.doc.undo() {
            self.chunks.invalidate(self.doc.map(), &changes);
        }
    }

    pub fn redo(&mut self) {
        self.tools.end_stroke(&mut self.doc);
        if let Some(changes) = self.doc.redo() {
            self.chunks.invalidate(self.doc.map(), &changes);
        }
    }

    /// Redraws what an edit changed, or reports why it failed.
    pub(crate) fn changed(&mut self, result: Result<Changes, EditError>) -> Option<String> {
        match result {
            Ok(changes) => {
                self.chunks.invalidate(self.doc.map(), &changes);
                None
            }
            Err(error) => Some(format!("Edit failed: {error}")),
        }
    }

    /// Copy, cut, paste, delete (on the selection, or else on `at` or the tile last hovered) and
    /// deselect.
    pub fn tile_action(
        &mut self,
        action: TileAction,
        at: Option<Coord3>,
        edit: &EditInput,
        env: &EnvState,
    ) -> TabOutput {
        let at = at.or_else(|| self.last_hovered.map(|(x, y)| Coord3::new(x, y, self.z)));
        let mut output = TabOutput::default();
        let (visibility, defaults) = (edit.visibility, &env.defaults);
        match action {
            TileAction::Copy => output.copied = self.tools.copy(&self.doc, at, visibility),
            TileAction::Cut => match self.tools.cut(&mut self.doc, at, visibility, defaults) {
                Ok((copied, changes)) => {
                    output.copied = copied;
                    output.error = self.changed(Ok(changes));
                }
                Err(error) => output.error = self.changed(Err(error)),
            },
            TileAction::Paste => {
                if let (Some(clipboard), Some(at)) = (edit.clipboard, at) {
                    let result = self.tools.paste(&mut self.doc, clipboard, at, defaults);
                    output.error = self.changed(result);
                    output.tool = Some(Tool::Select);
                }
            }
            TileAction::Delete => {
                let result = self
                    .tools
                    .delete_tiles(&mut self.doc, at, visibility, defaults);
                output.error = self.changed(result);
            }
            TileAction::Deselect => self.tools.deselect(&mut self.doc),
        }
        output
    }

    /// Saves the map to `path`, which becomes its file.
    pub fn save_as(&mut self, path: &Path) -> Result<(), String> {
        self.tools.end_stroke(&mut self.doc);
        self.doc
            .save_as(path)
            .map_err(|e| format!("Saving {}: {e}", path.display()))
    }

    /// Shows the tile: its z-level, centred in the view, flashing for a moment.
    pub fn focus(&mut self, coord: Coord3) {
        self.set_z(coord.z);
        let tile = view::tile_rect(coord.x, coord.y, self.doc.map().size());
        let center = Point::new(
            (tile.min.x + tile.max.x) / 2.0,
            (tile.min.y + tile.max.y) / 2.0,
        );
        self.camera
            .center_on(center, to_point(self.view_rect.size()));
        self.needs_fit = false;
        self.flash = Some((coord, Instant::now()));
    }

    /// Focuses on the selected tiles: everything else is dimmed, until [`clear_focus`]. The
    /// focus keeps these tiles when the selection changes.
    ///
    /// [`clear_focus`]: Self::clear_focus
    pub fn focus_on_selection(&mut self) {
        let tiles = self.tools.selection().clone();
        self.focus_tiles = (!tiles.is_empty()).then(|| Focus {
            tiles,
            size: Coord3::new(0, 0, 0),
            outside: Vec::new(),
        });
    }

    pub fn clear_focus(&mut self) {
        self.focus_tiles = None;
    }

    pub fn has_focus(&self) -> bool {
        self.focus_tiles.is_some()
    }

    /// The tiles in focus, if there is a focus.
    pub fn focused_tiles(&self) -> Option<&Selection> {
        self.focus_tiles.as_ref().map(|focus| &focus.tiles)
    }

    /// Hides single atoms (the search panel's filter).
    pub fn set_atom_filter(&mut self, filter: &AtomFilter) {
        self.chunks.set_atom_filter(filter);
    }

    pub fn zoom_to(&mut self, step: i32) {
        let center = to_point(self.view_rect.size() / 2.0);
        self.camera.zoom_at(center, step - self.camera.step());
    }

    /// Shows the map view and its status bar in the rest of `ui`.
    pub fn show(&mut self, ui: &mut egui::Ui, env: &mut EnvState, edit: &EditInput) -> TabOutput {
        egui::Panel::bottom(("status", self.id)).show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::no_frame()
            .show(ui, |ui| self.canvas(ui, env, edit))
            .inner
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let text = match self.hovered {
                Some((x, y)) => format!("X:{x:03} Y:{y:03}"),
                None => "out of bounds".to_owned(),
            };
            ui.monospace(text)
                .on_hover_text("Tile coordinates of the mouse");
            if let Some((atom, _)) = &self.hovered_atom {
                ui.separator();
                ui.monospace(&atom.prefab.path)
                    .on_hover_text("The atom under the mouse");
            }
            let selected = self.tools.selection().len();
            if selected > 0 {
                ui.separator();
                ui.monospace(format!("{selected} selected"))
                    .on_hover_text("Selected tiles (Ctrl+D deselects)");
            }
            if let Some(focus) = &self.focus_tiles {
                ui.separator();
                if ui
                    .link(format!("{} in focus", focus.tiles.len()))
                    .on_hover_text("Tiles in focus; the rest is dimmed. Click to clear the focus")
                    .clicked()
                {
                    self.clear_focus();
                }
            }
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

    fn canvas(&mut self, ui: &mut egui::Ui, env: &mut EnvState, edit: &EditInput) -> TabOutput {
        let (visibility, multi_z) = (edit.visibility, edit.multi_z);
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        self.view_rect = rect;
        if self.needs_fit && rect.width() > 0.0 {
            self.camera
                .fit(to_point(rect.size()), self.doc.map().size());
            self.needs_fit = false;
        }
        self.handle_input(ui, &response, rect);
        // The atom under the mouse, from the chunks as last drawn, so it is the one on screen.
        self.hovered_atom = self.hover_world.and_then(|world| {
            let hit = self
                .chunks
                .atom_at(self.z, world, env.looks.sprites().atlas())?;
            let atom = AtomRef::at(self.doc.map(), hit.coord, hit.index)?;
            Some((atom, hit.quad))
        });
        let mut output = self.run_tool(ui, &response, env, edit);
        if response.secondary_clicked() {
            self.tools.end_stroke(&mut self.doc);
            self.menu_tile = self.hovered.map(|(x, y)| Coord3::new(x, y, self.z));
        }
        self.quick_drag = false;
        if self.menu_tile.is_some() {
            output.merge(self.tile_menu(&response, env, edit));
        }
        // A quick edit let go of while the menu closed: make it its undo step.
        if !self.quick_drag && !self.tools.is_active() && self.doc.is_editing() {
            self.doc.commit();
        }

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
        // Before the textures are synced: a prefab not drawn yet is packed into the atlas here.
        let ghost_look = edit.prefab.map(|prefab| env.looks.look(&env.env, prefab));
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
        self.paint_focus(&painter);

        // Map border and hovered tile, one screen pixel wide.
        let pixel = 1.0 / self.camera.zoom();
        let world = map_world_size(self.doc.map().size());
        painter.rect_stroke(
            Rect::from_min_size(Pos2::ZERO, Vec2::new(world.x, world.y)),
            0.0,
            Stroke::new(pixel, Color32::from_gray(90)),
            StrokeKind::Outside,
        );
        let mods = ui.input(read_mods);
        self.paint_preview(
            &painter,
            env,
            edit,
            mods,
            pixel,
            ghost_look.as_ref(),
            visible,
        );
        output
    }

    fn tool_input<'a>(
        &'a self,
        env: &'a EnvState,
        edit: &EditInput<'a>,
        mods: ToolMods,
    ) -> ToolInput<'a> {
        ToolInput {
            tile: self.hovered.map(|(x, y)| Coord3::new(x, y, self.z)),
            world: self.hover_world,
            atom: self.hovered_atom.as_ref().map(|(atom, _)| atom),
            prefab: edit.prefab,
            mods,
            visibility: edit.visibility,
            defaults: &env.defaults,
            env: Some(&env.env),
        }
    }

    /// Turns the left mouse button into tool presses, drags and releases.
    fn run_tool(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        env: &EnvState,
        edit: &EditInput,
    ) -> TabOutput {
        let (pressed, down, space, mods) = ui.input(|i| {
            (
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.key_down(Key::Space),
                read_mods(i),
            )
        });
        // Built from fields, not `tool_input`, so `doc` and `tools` can be borrowed apart.
        let input = ToolInput {
            tile: self.hovered.map(|(x, y)| Coord3::new(x, y, self.z)),
            world: self.hover_world,
            atom: self.hovered_atom.as_ref().map(|(atom, _)| atom),
            prefab: edit.prefab,
            mods,
            visibility: edit.visibility,
            defaults: &env.defaults,
            env: Some(&env.env),
        };
        let result = if pressed && response.hovered() && !space {
            self.tools.press(&mut self.doc, input)
        } else if self.tools.is_active() && down {
            self.tools.drag(&mut self.doc, input)
        } else if self.tools.is_active() {
            self.tools.release(&mut self.doc, input)
        } else {
            return TabOutput::default();
        };
        match result {
            Ok(result) => {
                self.chunks.invalidate(self.doc.map(), &result.changes);
                TabOutput {
                    picked: result.picked,
                    ..TabOutput::default()
                }
            }
            Err(error) => TabOutput {
                error: Some(format!("Edit failed: {error}")),
                ..TabOutput::default()
            },
        }
    }

    /// Highlights what the tool will change: tile overlays, the selected prefab's ghost where Add
    /// or Fill would place it, and the hovered atom tinted and outlined.
    #[allow(clippy::too_many_arguments)]
    fn paint_preview(
        &self,
        painter: &egui::Painter,
        env: &EnvState,
        edit: &EditInput,
        mods: ToolMods,
        pixel: f32,
        ghost_look: Option<&view::Look>,
        visible: view::Rect,
    ) {
        let preview = self.tools.preview(self.tool_input(env, edit, mods));
        let size = self.doc.map().size();
        let tile_rect = |c: Coord3| to_rect(view::tile_rect(c.x, c.y, size));
        let selection = self.tools.selection();
        if selection.z() == Some(self.z) {
            for (y, x0, x1) in selection.runs() {
                let rect = tile_rect(Coord3::new(x0, y, self.z))
                    .union(tile_rect(Coord3::new(x1, y, self.z)));
                painter.rect_filled(rect, 0.0, SELECT_FILL);
            }
            let stroke = Stroke::new(pixel, SELECT_BORDER);
            for (coord, border) in selection.border() {
                let r = tile_rect(coord);
                let sides = [
                    (border.north, r.left_top(), r.right_top()),
                    (border.south, r.left_bottom(), r.right_bottom()),
                    (border.east, r.right_top(), r.right_bottom()),
                    (border.west, r.left_top(), r.left_bottom()),
                ];
                for (on, a, b) in sides {
                    if on {
                        painter.line_segment([a, b], stroke);
                    }
                }
            }
        }
        for (coord, mark) in preview.tiles {
            if coord.z != self.z {
                continue;
            }
            let (fill, border) = match mark {
                Mark::Normal => (OVERLAY_FILL, Color32::WHITE),
                Mark::Alt => (OVERLAY_FILL, GOLD),
                Mark::Erase => (ERASE_FILL, GOLD),
                Mark::Pick => (Color32::TRANSPARENT, Color32::GREEN),
            };
            let rect = tile_rect(coord);
            painter.rect_filled(rect, 0.0, fill);
            painter.rect_stroke(rect, 0.0, Stroke::new(pixel, border), StrokeKind::Inside);
        }
        if let Some((a, b, mark)) = preview.area {
            let fill = match mark {
                Mark::Alt => GOLD.gamma_multiply(0.25),
                _ => OVERLAY_FILL,
            };
            painter.rect_filled(tile_rect(a).union(tile_rect(b)), 0.0, fill);
        }
        if let Some((coord, start)) = self.flash
            && coord.z == self.z
            && start.elapsed() < FLASH_TIME
        {
            // Blinks three times.
            let phase = start.elapsed().as_secs_f32() / FLASH_TIME.as_secs_f32() * 6.0;
            if (phase as i32) % 2 == 0 {
                painter.rect_stroke(
                    tile_rect(coord),
                    0.0,
                    Stroke::new(3.0 * pixel, GOLD),
                    StrokeKind::Outside,
                );
            }
            painter.ctx().request_repaint();
        }
        if let Some(&look) = ghost_look {
            let [dx, dy] = preview.ghost_offset;
            let look = view::Look {
                offset: [look.offset[0] + dx, look.offset[1] + dy],
                ..look
            };
            let quads = view::ghost_quads(&look, &preview.ghost, size, visible);
            for mesh in quad_meshes(env, &quads, |color| color.gamma_multiply(GHOST_OPACITY)) {
                painter.add(Shape::Mesh(mesh));
            }
        }
        if let (Some(mark), Some((_, quad))) = (preview.atom, &self.hovered_atom) {
            let (color, tint) = match mark {
                Mark::Erase => (Color32::RED, ERASE_TINT),
                _ => (Color32::GREEN, PICK_TINT),
            };
            // The sprite again, multiplied by the tint, over itself.
            for mesh in quad_meshes(env, std::slice::from_ref(quad), |_| tint) {
                painter.add(Shape::Mesh(mesh));
            }
            painter.rect_stroke(
                to_rect(quad.rect),
                0.0,
                Stroke::new(2.0 * pixel, color),
                StrokeKind::Inside,
            );
        }
    }

    /// Dims what is outside the focus: on its z-level the tiles outside it, on others all of it.
    fn paint_focus(&mut self, painter: &egui::Painter) {
        let size = self.doc.map().size();
        let Some(focus) = &mut self.focus_tiles else {
            return;
        };
        let world = map_world_size(size);
        if focus.tiles.z() != Some(self.z) {
            let map = Rect::from_min_size(Pos2::ZERO, Vec2::new(world.x, world.y));
            painter.rect_filled(map, 0.0, FOCUS_DIM);
            return;
        }
        if focus.size != size {
            focus.size = size;
            focus.outside = focus.tiles.outside_runs(size.x, size.y);
        }
        let tile_rect = |x, y| to_rect(view::tile_rect(x, y, size));
        for &(y, x0, x1) in &focus.outside {
            painter.rect_filled(tile_rect(x0, y).union(tile_rect(x1, y)), 0.0, FOCUS_DIM);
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
        // Middle drag pans; so does moving the mouse over the map with Space held (no click
        // needed), unless Space is being typed into a text box.
        let space = ui.input(|i| i.key_down(Key::Space)) && !ui.ctx().egui_wants_keyboard_input();
        if response.dragged_by(PointerButton::Middle) {
            self.camera.pan_by(to_point(response.drag_delta()));
        } else if space && (response.contains_pointer() || response.dragged()) {
            self.camera
                .pan_by(to_point(ui.input(|i| i.pointer.delta())));
        }

        self.hovered = None;
        self.hover_world = None;
        if let Some(pointer) = response.hover_pos() {
            let local = to_point(pointer - rect.min);
            let wheel = wheel_points(ui);
            self.wheel += wheel;
            let steps = (self.wheel / POINTS_PER_NOTCH).trunc();
            if steps != 0.0 {
                self.wheel -= steps * POINTS_PER_NOTCH;
                self.camera.zoom_at(local, steps as i32);
            }
            let world = self.camera.screen_to_world(local);
            self.hover_world = Some(world);
            self.hovered = tile_at(world, self.doc.map().size());
            if self.hovered.is_some() {
                self.last_hovered = self.hovered;
            }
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
    quad_meshes(env, quads, |color| color)
}

/// Meshes for quads, each drawn in `color` of its own colour.
fn quad_meshes(
    env: &EnvState,
    quads: &[view::Quad],
    color: impl Fn(Color32) -> Color32,
) -> Vec<Arc<Mesh>> {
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
            color(Color32::from_rgba_unmultiplied(r, g, b, a)),
        );
    }
    meshes.into_iter().map(Arc::new).collect()
}

fn read_mods(input: &egui::InputState) -> ToolMods {
    ToolMods {
        alt: input.modifiers.alt,
        ctrl: input.modifiers.command,
        shift: input.modifiers.shift,
    }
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
