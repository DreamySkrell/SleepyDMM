//! SleepyDMM GUI.
//!
//! For now this is only the stage 0 render spike: it draws every prefab of a map as a textured
//! quad (colour from a generated atlas, no real icons yet) using cached per-chunk egui meshes,
//! to check that egui can render the largest maps fast enough.
//!
//! ```text
//! sleepydmm-app --map <file.dmm>              interactive: drag to pan, scroll to zoom, PgUp/PgDn for z
//! sleepydmm-app --map <file.dmm> --bench 5    vsync off; prints frame rates zoomed-to-fit and at 1:1, then exits
//! ```

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, FontId, Mesh, Pos2, Rect, Sense, Shape, TextureHandle,
    TextureOptions, Vec2, emath::TSTransform,
};
use eyre::eyre;
use sleepydmm_core::map::{Coord3, GridMap};

/// World size of one tile, in points at zoom 1.
const TILE: f32 = 32.0;
/// Chunk size in tiles. Each chunk is one cached mesh.
const CHUNK: i32 = 16;
/// The atlas is ATLAS_CELLS x ATLAS_CELLS cells of 32x32 pixels.
const ATLAS_CELLS: usize = 32;

struct Args {
    map: Option<PathBuf>,
    bench_secs: Option<f32>,
}

fn parse_args() -> eyre::Result<Args> {
    let mut args = Args {
        map: None,
        bench_secs: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--map" => {
                args.map = Some(it.next().ok_or_else(|| eyre!("--map needs a path"))?.into())
            }
            "--bench" => {
                let secs = it.next().ok_or_else(|| eyre!("--bench needs seconds"))?;
                args.bench_secs = Some(secs.parse()?);
            }
            other => return Err(eyre!("unknown argument {other:?}")),
        }
    }
    if args.bench_secs.is_some() && args.map.is_none() {
        return Err(eyre!("--bench needs --map"));
    }
    Ok(args)
}

fn main() -> eyre::Result<()> {
    let args = parse_args()?;

    let map = match &args.map {
        Some(path) => {
            let start = Instant::now();
            let map = GridMap::from_file(path)?;
            println!(
                "loaded {} ({}) in {:.2?}",
                path.display(),
                map.size(),
                start.elapsed()
            );
            Some(map)
        }
        None => None,
    };

    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1600.0, 900.0]),
        ..Default::default()
    };
    if args.bench_secs.is_some() {
        options.wgpu_options.surface.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
    }

    let bench_secs = args.bench_secs;
    eframe::run_native(
        "SleepyDMM",
        options,
        Box::new(move |cc| {
            let atlas = make_atlas(&cc.egui_ctx);
            Ok(Box::new(SpikeApp {
                view: map.map(|map| MapView::new(map, atlas)),
                bench: bench_secs.map(Bench::new),
                last_frame: Instant::now(),
                frame_ms: 0.0,
            }))
        }),
    )
    .map_err(|e| eyre!("{e}"))
}

/// A generated texture atlas: each cell has its own colour, a border and a diagonal, so drawing
/// samples a real texture like icons will.
fn make_atlas(ctx: &egui::Context) -> TextureHandle {
    let side = ATLAS_CELLS * 32;
    let mut rgba = vec![0u8; side * side * 4];
    for cell in 0..ATLAS_CELLS * ATLAS_CELLS {
        let (cx, cy) = (cell % ATLAS_CELLS, cell / ATLAS_CELLS);
        let base = [
            (cell * 97 % 200 + 40) as u8,
            (cell * 57 % 200 + 40) as u8,
            (cell * 31 % 200 + 40) as u8,
        ];
        for py in 0..32 {
            for px in 0..32 {
                let edge = px == 0 || py == 0 || px == 31 || py == 31 || px == py;
                let shade = if edge { 2 } else { 1 };
                let i = ((cy * 32 + py) * side + cx * 32 + px) * 4;
                rgba[i] = base[0] / shade;
                rgba[i + 1] = base[1] / shade;
                rgba[i + 2] = base[2] / shade;
                rgba[i + 3] = 255;
            }
        }
    }
    let image = ColorImage::from_rgba_unmultiplied([side, side], &rgba);
    ctx.load_texture("atlas", image, TextureOptions::NEAREST)
}

fn atlas_uv(path: &str) -> Rect {
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    let cell = hasher.finish() as usize % (ATLAS_CELLS * ATLAS_CELLS);
    let step = 1.0 / ATLAS_CELLS as f32;
    let min = Pos2::new(
        (cell % ATLAS_CELLS) as f32 * step,
        (cell / ATLAS_CELLS) as f32 * step,
    );
    Rect::from_min_size(min, Vec2::splat(step))
}

struct Chunk {
    /// Bounds in world coordinates.
    bounds: Rect,
    mesh: Arc<Mesh>,
    quads: usize,
}

struct MapView {
    map: GridMap,
    atlas: TextureHandle,
    z: i32,
    chunks: Vec<Chunk>,
    /// Screen position of the world origin, relative to the view's top-left.
    pan: Vec2,
    zoom: f32,
    needs_fit: bool,
}

impl MapView {
    fn new(map: GridMap, atlas: TextureHandle) -> MapView {
        let mut view = MapView {
            map,
            atlas,
            z: 1,
            chunks: Vec::new(),
            pan: Vec2::ZERO,
            zoom: 1.0,
            needs_fit: true,
        };
        view.build_chunks();
        view
    }

    fn build_chunks(&mut self) {
        let start = Instant::now();
        let size = self.map.size();
        let world_y = |y: i32| (size.y - y) as f32 * TILE;
        self.chunks.clear();
        for cy in 0..(size.y + CHUNK - 1) / CHUNK {
            for cx in 0..(size.x + CHUNK - 1) / CHUNK {
                let mut mesh = Mesh::with_texture(self.atlas.id());
                let mut quads = 0;
                let mut bounds = Rect::NOTHING;
                for y in (cy * CHUNK + 1)..=((cy + 1) * CHUNK).min(size.y) {
                    for x in (cx * CHUNK + 1)..=((cx + 1) * CHUNK).min(size.x) {
                        let tile = self.map.grid().get(Coord3::new(x, y, self.z)).unwrap();
                        let rect = Rect::from_min_size(
                            Pos2::new((x - 1) as f32 * TILE, world_y(y)),
                            Vec2::splat(TILE),
                        );
                        bounds = bounds.union(rect);
                        // Map order is objs.., turf, area: draw turf first, objs on top,
                        // area last as a faint overlay.
                        for prefab in tile.prefabs.iter().rev() {
                            let is_area = prefab.path.starts_with("/area");
                            if is_area {
                                continue;
                            }
                            mesh.add_rect_with_uv(rect, atlas_uv(&prefab.path), Color32::WHITE);
                            quads += 1;
                        }
                        if let Some(area) = tile.get_area() {
                            let faint = Color32::from_rgba_premultiplied(40, 40, 40, 40);
                            mesh.add_rect_with_uv(rect, atlas_uv(&area.path), faint);
                            quads += 1;
                        }
                    }
                }
                self.chunks.push(Chunk {
                    bounds,
                    mesh: Arc::new(mesh),
                    quads,
                });
            }
        }
        let quads: usize = self.chunks.iter().map(|c| c.quads).sum();
        println!(
            "built {} chunks, {quads} quads for z={} in {:.2?}",
            self.chunks.len(),
            self.z,
            start.elapsed()
        );
    }

    fn fit(&mut self, view: Rect) {
        let size = self.map.size();
        let world = Vec2::new(size.x as f32 * TILE, size.y as f32 * TILE);
        self.zoom = (view.width() / world.x).min(view.height() / world.y);
        self.pan = (view.size() - world * self.zoom) / 2.0;
    }

    fn one_to_one(&mut self, view: Rect) {
        let size = self.map.size();
        let world = Vec2::new(size.x as f32 * TILE, size.y as f32 * TILE);
        self.zoom = 1.0;
        self.pan = (view.size() - world) / 2.0;
    }

    /// Handles input and draws the map. Returns the number of quads drawn.
    fn show(&mut self, ui: &mut egui::Ui) -> usize {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::drag());
        if self.needs_fit {
            self.fit(rect);
            self.needs_fit = false;
        }

        if response.dragged() {
            self.pan += response.drag_delta();
        }
        if let Some(pointer) = response.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let factor = (scroll * 0.002).exp();
                let anchor = pointer - rect.min;
                self.pan = anchor - (anchor - self.pan) * factor;
                self.zoom *= factor;
            }
        }
        let (up, down) = ui.input(|i| {
            (
                i.key_pressed(egui::Key::PageUp),
                i.key_pressed(egui::Key::PageDown),
            )
        });
        let z_levels = self.map.size().z;
        if up && self.z < z_levels {
            self.z += 1;
            self.build_chunks();
        }
        if down && self.z > 1 {
            self.z -= 1;
            self.build_chunks();
        }

        let to_screen = TSTransform::new(rect.min.to_vec2() + self.pan, self.zoom);
        let visible_world = to_screen.inverse() * rect;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(40, 36, 80));
        let mut drawn = 0;
        for chunk in &self.chunks {
            if chunk.bounds.intersects(visible_world) {
                let mut mesh = (*chunk.mesh).clone();
                mesh.transform(to_screen);
                painter.add(Shape::mesh(mesh));
                drawn += chunk.quads;
            }
        }
        drawn
    }
}

/// Benchmark phases: zoomed to fit the whole map, then 1:1.
struct Bench {
    secs: f32,
    phase: usize,
    phase_start: Instant,
    frames: Vec<f32>,
}

const BENCH_PHASES: [&str; 2] = ["zoomed to fit", "1:1"];
const BENCH_WARMUP: Duration = Duration::from_secs(1);

impl Bench {
    fn new(secs: f32) -> Bench {
        Bench {
            secs,
            phase: 0,
            phase_start: Instant::now(),
            frames: Vec::new(),
        }
    }
}

struct SpikeApp {
    view: Option<MapView>,
    bench: Option<Bench>,
    last_frame: Instant,
    frame_ms: f32,
}

impl eframe::App for SpikeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now - self.last_frame;
        self.last_frame = now;
        self.frame_ms = self.frame_ms * 0.9 + dt.as_secs_f32() * 1000.0 * 0.1;

        let Some(view) = &mut self.view else {
            ui.label("SleepyDMM render spike. Run with --map <file.dmm>.");
            return;
        };

        let drawn = view.show(ui);
        let info = format!(
            "z {}/{}  zoom {:.3}  quads drawn {drawn}  frame {:.2} ms ({:.0} fps)",
            view.z,
            view.map.size().z,
            view.zoom,
            self.frame_ms,
            1000.0 / self.frame_ms
        );
        let painter = ui.painter();
        let pos = ui.max_rect().left_top() + Vec2::splat(8.0);
        let galley = painter.layout_no_wrap(info, FontId::monospace(14.0), Color32::WHITE);
        painter.rect_filled(
            Rect::from_min_size(pos, galley.size()).expand(4.0),
            2.0,
            Color32::from_black_alpha(200),
        );
        painter.galley(pos, galley, Color32::WHITE);

        if let Some(bench) = &mut self.bench {
            ui.ctx().request_repaint();
            let elapsed = bench.phase_start.elapsed();
            if elapsed > BENCH_WARMUP {
                bench.frames.push(dt.as_secs_f32() * 1000.0);
            }
            if elapsed > BENCH_WARMUP + Duration::from_secs_f32(bench.secs) {
                let mut frames = std::mem::take(&mut bench.frames);
                frames.sort_by(f32::total_cmp);
                let avg = frames.iter().sum::<f32>() / frames.len() as f32;
                let p99 = frames[(frames.len() * 99 / 100).min(frames.len() - 1)];
                println!(
                    "bench [{}]: {} frames, avg {avg:.2} ms ({:.0} fps), p99 {p99:.2} ms, {drawn} quads/frame",
                    BENCH_PHASES[bench.phase],
                    frames.len(),
                    1000.0 / avg,
                );
                bench.phase += 1;
                bench.phase_start = Instant::now();
                match bench.phase {
                    1 => view.one_to_one(ui.max_rect()),
                    _ => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                }
            }
        }
    }
}
