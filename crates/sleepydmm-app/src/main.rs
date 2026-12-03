//! SleepyDMM GUI.
//!
//! For now this is only the render spike: it loads a codebase, draws every prefab of a map with its
//! real sprite (packed into `sleepydmm_env`'s atlas) using cached per-chunk egui meshes, to check
//! that egui can render the largest maps fast enough.
//!
//! ```text
//! sleepydmm-app --dme <file.dme> --map <file.dmm>              interactive: drag to pan, scroll to zoom, PgUp/PgDn for z
//! sleepydmm-app --dme <file.dme> --map <file.dmm> --bench 5    vsync off; prints frame rates zoomed-to-fit and at 1:1, then exits
//! ```

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, ColorImage, FontId, Mesh, Pos2, Rect, Sense, Shape, TextureHandle,
    TextureOptions, Vec2, emath::TSTransform,
};
use eyre::eyre;
use sleepydmm_core::env::{AtlasSlot, DrawOrder, Environment, SpriteAtlas};
use sleepydmm_core::map::{Coord3, GridMap, Prefab};

/// World size of one tile, in points at zoom 1.
const TILE: f32 = 32.0;
/// Chunk size in tiles. Each chunk is one cached mesh.
const CHUNK: i32 = 16;
/// Atlas page size in pixels.
const ATLAS_PAGE: u32 = 4096;

struct Args {
    dme: Option<PathBuf>,
    map: Option<PathBuf>,
    bench_secs: Option<f32>,
}

fn parse_args() -> eyre::Result<Args> {
    let mut args = Args {
        dme: None,
        map: None,
        bench_secs: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dme" => {
                args.dme = Some(it.next().ok_or_else(|| eyre!("--dme needs a path"))?.into())
            }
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
    if args.map.is_some() && args.dme.is_none() {
        return Err(eyre!("--map needs --dme"));
    }
    Ok(args)
}

fn main() -> eyre::Result<()> {
    let args = parse_args()?;

    let loaded = match (&args.dme, &args.map) {
        (Some(dme), Some(path)) => {
            let env = Environment::load(dme)?;
            println!("loaded {} in {:.2?}", dme.display(), env.load_time);
            let start = Instant::now();
            let map = GridMap::from_file(path)?;
            println!(
                "loaded {} ({}) in {:.2?}",
                path.display(),
                map.size(),
                start.elapsed()
            );
            Some((env, map))
        }
        _ => None,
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
            Ok(Box::new(SpikeApp {
                view: loaded.map(|(env, map)| MapView::new(&cc.egui_ctx, env, map)),
                bench: bench_secs.map(Bench::new),
                last_frame: Instant::now(),
                frame_ms: 0.0,
            }))
        }),
    )
    .map_err(|e| eyre!("{e}"))
}

/// How one prefab is drawn, worked out once per distinct prefab.
#[derive(Clone, Copy)]
struct Look {
    order: DrawOrder,
    slot: Option<AtlasSlot>,
    offset: Vec2,
    color: Color32,
}

/// One quad of a chunk, before sorting.
struct Quad {
    order: DrawOrder,
    page: usize,
    rect: Rect,
    uv: Rect,
    color: Color32,
}

struct Chunk {
    /// Bounds in world coordinates.
    bounds: Rect,
    /// Meshes in draw order; consecutive quads on the same atlas page share one.
    meshes: Vec<Arc<Mesh>>,
    quads: usize,
}

/// How a prefab looks, from the cache or worked out now.
fn look(
    env: &Environment,
    sprites: &mut SpriteAtlas,
    looks: &mut HashMap<String, Look>,
    prefab: &Prefab,
) -> Look {
    let key = prefab.to_string();
    if let Some(&look) = looks.get(&key) {
        return look;
    }
    let vars = env.render_vars(prefab);
    let [r, g, b, a] = vars.color;
    let look = Look {
        order: vars.draw_order(&prefab.path),
        slot: sprites.slot(&vars).slot(),
        offset: Vec2::new(vars.offset_x as f32, -vars.offset_y as f32),
        color: Color32::from_rgba_unmultiplied(r, g, b, a),
    };
    looks.insert(key, look);
    look
}

struct MapView {
    env: Environment,
    map: GridMap,
    sprites: SpriteAtlas,
    /// Keyed by the prefab's text form, since `Prefab` isn't `Hash`.
    looks: HashMap<String, Look>,
    /// One texture per atlas page.
    textures: Vec<TextureHandle>,
    z: i32,
    chunks: Vec<Chunk>,
    /// Screen position of the world origin, relative to the view's top-left.
    pan: Vec2,
    zoom: f32,
    needs_fit: bool,
}

impl MapView {
    fn new(ctx: &egui::Context, env: Environment, map: GridMap) -> MapView {
        let sprites = SpriteAtlas::new(env.root_dir(), ATLAS_PAGE);
        let mut view = MapView {
            env,
            map,
            sprites,
            looks: HashMap::new(),
            textures: Vec::new(),
            z: 1,
            chunks: Vec::new(),
            pan: Vec2::ZERO,
            zoom: 1.0,
            needs_fit: true,
        };
        view.build_chunks(ctx);
        view
    }

    /// Uploads the atlas pages that changed: new pages whole, others just the changed region.
    fn upload_atlas(&mut self, ctx: &egui::Context) {
        let size = ATLAS_PAGE as usize;
        for (page, region) in self.sprites.take_dirty() {
            let pixels = self.sprites.atlas().pages()[page].pixels();
            if page >= self.textures.len() {
                let image = ColorImage::from_rgba_unmultiplied([size, size], pixels);
                let name = format!("atlas-{page}");
                self.textures
                    .push(ctx.load_texture(name, image, TextureOptions::NEAREST));
                continue;
            }
            let (x, y) = (region.x as usize, region.y as usize);
            let (w, h) = (region.width as usize, region.height as usize);
            let mut rgba = Vec::with_capacity(w * h * 4);
            for row in y..y + h {
                let start = (row * size + x) * 4;
                rgba.extend_from_slice(&pixels[start..start + w * 4]);
            }
            let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            self.textures[page].set_partial([x, y], image, TextureOptions::NEAREST);
        }
    }

    fn build_chunks(&mut self, ctx: &egui::Context) {
        let start = Instant::now();
        let size = self.map.size();
        let tile_bottom = |y: i32| (size.y - y + 1) as f32 * TILE;
        let page_size = ATLAS_PAGE;
        self.chunks.clear();
        let mut chunks = Vec::new();
        for cy in 0..(size.y + CHUNK - 1) / CHUNK {
            for cx in 0..(size.x + CHUNK - 1) / CHUNK {
                let mut quads = Vec::new();
                // Rows from the top, so that at equal order southern atoms cover northern ones.
                for y in ((cy * CHUNK + 1)..=((cy + 1) * CHUNK).min(size.y)).rev() {
                    for x in (cx * CHUNK + 1)..=((cx + 1) * CHUNK).min(size.x) {
                        let tile = self.map.grid().get(Coord3::new(x, y, self.z)).unwrap();
                        for prefab in &tile.prefabs {
                            let look = look(&self.env, &mut self.sprites, &mut self.looks, prefab);
                            let Some(slot) = look.slot else { continue };
                            let min = Pos2::new(
                                (x - 1) as f32 * TILE,
                                tile_bottom(y) - slot.height as f32,
                            ) + look.offset;
                            let [u0, v0, u1, v1] = slot.uv(page_size);
                            quads.push(Quad {
                                order: look.order,
                                page: slot.page,
                                rect: Rect::from_min_size(
                                    min,
                                    Vec2::new(slot.width as f32, slot.height as f32),
                                ),
                                uv: Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)),
                                color: look.color,
                            });
                        }
                    }
                }
                // Stable, so equal orders keep tile and map order.
                quads.sort_by_key(|quad| quad.order);
                chunks.push(quads);
            }
        }
        self.upload_atlas(ctx);
        for quads in chunks {
            let mut bounds = Rect::NOTHING;
            let mut meshes: Vec<Mesh> = Vec::new();
            let mut last_page = None;
            for quad in &quads {
                if last_page != Some(quad.page) {
                    meshes.push(Mesh::with_texture(self.textures[quad.page].id()));
                    last_page = Some(quad.page);
                }
                let mesh = meshes.last_mut().expect("pushed above");
                mesh.add_rect_with_uv(quad.rect, quad.uv, quad.color);
                bounds = bounds.union(quad.rect);
            }
            self.chunks.push(Chunk {
                bounds,
                meshes: meshes.into_iter().map(Arc::new).collect(),
                quads: quads.len(),
            });
        }
        let quads: usize = self.chunks.iter().map(|c| c.quads).sum();
        println!(
            "built {} chunks, {quads} quads for z={} in {:.2?} ({} icon files, {} atlas pages)",
            self.chunks.len(),
            self.z,
            start.elapsed(),
            self.sprites.icons().len(),
            self.textures.len(),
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
            self.build_chunks(ui.ctx());
        }
        if down && self.z > 1 {
            self.z -= 1;
            self.build_chunks(ui.ctx());
        }

        let to_screen = TSTransform::new(rect.min.to_vec2() + self.pan, self.zoom);
        let visible_world = to_screen.inverse() * rect;
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(40, 36, 80));
        let mut drawn = 0;
        for chunk in &self.chunks {
            if chunk.bounds.intersects(visible_world) {
                for mesh in &chunk.meshes {
                    let mut mesh = (**mesh).clone();
                    mesh.transform(to_screen);
                    painter.add(Shape::mesh(mesh));
                }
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
            ui.label("SleepyDMM render spike. Run with --dme <file.dme> --map <file.dmm>.");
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
