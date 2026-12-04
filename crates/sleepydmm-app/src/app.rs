//! The editor window: menus, panels, map tabs, and loading on background threads.
//!
//! As in StrongDMM, an environment (`.dme`) is opened first and maps are opened in it; opening
//! another environment closes the maps.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use sleepydmm_core::Document;
use sleepydmm_core::env::Environment;
use sleepydmm_core::view::Visibility;

use crate::env_state::{EnvState, file_name};
use crate::inspector::Inspector;
use crate::map_tab::MapTab;
use crate::panel_text::PanelText;
use crate::tree::EnvTree;

/// Something loading on a background thread.
struct Loading<T> {
    path: PathBuf,
    started: Instant,
    rx: Receiver<Result<T, String>>,
}

impl<T: Send + 'static> Loading<T> {
    fn spawn(
        ctx: &egui::Context,
        path: &Path,
        load: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
    ) -> Loading<T> {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = ctx.clone();
        let owned = path.to_owned();
        std::thread::spawn(move || {
            // The receiver may be gone if loading was abandoned.
            let _ = tx.send(load(&owned));
            ctx.request_repaint();
        });
        Loading {
            path: path.to_owned(),
            started: Instant::now(),
            rx,
        }
    }

    /// The result, once it's there.
    fn poll(&self) -> Option<Result<T, String>> {
        match self.rx.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the loading thread crashed".to_owned())),
        }
    }
}

/// View menu layer toggles, as StrongDMM's: label, path, shortcut key.
const LAYERS: [(&str, &str, Key, &str); 4] = [
    ("Show Area", "/area", Key::Num1, "Ctrl+1"),
    ("Show Turf", "/turf", Key::Num2, "Ctrl+2"),
    ("Show Object", "/obj", Key::Num3, "Ctrl+3"),
    ("Show Mob", "/mob", Key::Num4, "Ctrl+4"),
];

/// Benchmark phases: zoomed to fit the whole map, then 1:1.
pub struct Bench {
    secs: f32,
    phase: usize,
    phase_start: Option<Instant>,
    frames: Vec<f32>,
}

const BENCH_PHASES: [&str; 2] = ["zoomed to fit", "1:1"];
const BENCH_WARMUP: Duration = Duration::from_secs(1);

impl Bench {
    pub fn new(secs: f32) -> Bench {
        Bench {
            secs,
            phase: 0,
            phase_start: None,
            frames: Vec::new(),
        }
    }
}

pub struct SleepyApp {
    env: Option<EnvState>,
    env_loading: Option<Loading<Environment>>,
    map_loading: Vec<Loading<Document>>,
    /// Maps asked for while the environment was loading.
    queued_maps: Vec<PathBuf>,
    tabs: Vec<MapTab>,
    active: usize,
    visibility: Visibility,
    multi_z: bool,
    tree: EnvTree,
    inspector: Inspector,
    selected_type: Option<String>,
    errors: Vec<String>,
    /// The "Open Available Map" window, with its filter text, when open.
    available: Option<String>,
    title: String,
    bench: Option<Bench>,
    last_frame: Instant,
    frame_ms: f32,
    /// Salts the panel ids; Window > Reset Layout bumps it so panels start over at their default
    /// sizes.
    layout: u32,
    /// Text sizes of the side panels (Ctrl+wheel over a panel).
    tree_text: PanelText,
    prefabs_text: PanelText,
    vars_text: PanelText,
}

impl SleepyApp {
    pub fn new(
        ctx: &egui::Context,
        dme: Option<PathBuf>,
        maps: Vec<PathBuf>,
        bench: Option<Bench>,
    ) -> SleepyApp {
        let mut app = SleepyApp {
            env: None,
            env_loading: None,
            map_loading: Vec::new(),
            queued_maps: Vec::new(),
            tabs: Vec::new(),
            active: 0,
            visibility: Visibility::new(),
            multi_z: true,
            tree: EnvTree::default(),
            inspector: Inspector::default(),
            selected_type: None,
            errors: Vec::new(),
            available: None,
            title: String::new(),
            bench,
            last_frame: Instant::now(),
            frame_ms: 0.0,
            layout: 0,
            tree_text: PanelText::new(1.5),
            prefabs_text: PanelText::new(2.0),
            vars_text: PanelText::new(1.0),
        };
        if let Some(dme) = dme {
            app.load_env(ctx, &dme);
        }
        for map in maps {
            app.open_map(ctx, &map);
        }
        app
    }

    fn load_env(&mut self, ctx: &egui::Context, dme: &Path) {
        self.queued_maps.clear();
        self.env_loading = Some(Loading::spawn(ctx, dme, |dme| {
            Environment::load(dme).map_err(|e| e.to_string())
        }));
    }

    fn close_env(&mut self) {
        self.env = None;
        self.env_loading = None;
        self.queued_maps.clear();
        self.close_all();
        self.tree = EnvTree::default();
        self.inspector.reset();
        self.selected_type = None;
        self.visibility = Visibility::new();
        self.available = None;
    }

    fn open_map(&mut self, ctx: &egui::Context, path: &Path) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.is_same_file(path)) {
            self.active = index;
            return;
        }
        if self.map_loading.iter().any(|loading| loading.path == path) {
            return;
        }
        if self.env.is_none() {
            if self.env_loading.is_some() {
                self.queued_maps.push(path.to_owned());
            } else {
                self.errors
                    .push("Open an environment (.dme) before opening a map.".to_owned());
            }
            return;
        }
        self.map_loading.push(Loading::spawn(ctx, path, |path| {
            Document::open(path).map_err(|e| e.to_string())
        }));
    }

    /// Opens a `.dme` as the environment or a `.dmm` as a map.
    fn open_path(&mut self, ctx: &egui::Context, path: &Path) {
        let is = |ext: &str| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        };
        if is("dme") {
            self.load_env(ctx, path);
        } else if is("dmm") {
            self.open_map(ctx, path);
        } else {
            self.errors
                .push(format!("Not a .dme or .dmm file: {}", path.display()));
        }
    }

    fn open_dialog(&mut self, ctx: &egui::Context) {
        let mut dialog = rfd::FileDialog::new()
            .set_title("Open environment or map")
            .add_filter("Environment or map", &["dme", "dmm"]);
        if let Some(env) = &self.env {
            dialog = dialog.set_directory(env.env.root_dir());
        }
        if let Some(path) = dialog.pick_file() {
            self.open_path(ctx, &path);
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.tabs.remove(index);
            if self.active > index || self.active >= self.tabs.len() {
                self.active = self.active.saturating_sub(1);
            }
        }
    }

    fn close_all(&mut self) {
        self.tabs.clear();
        self.map_loading.clear();
        self.active = 0;
    }

    /// Takes in what the loading threads finished.
    fn poll_loading(&mut self, ctx: &egui::Context) {
        if let Some(loading) = &self.env_loading
            && let Some(result) = loading.poll()
        {
            let loading = self.env_loading.take().expect("checked above");
            match result {
                Ok(env) => {
                    println!(
                        "loaded {} in {:.2?} ({} types, {} diagnostics)",
                        loading.path.display(),
                        loading.started.elapsed(),
                        env.types().count(),
                        env.diagnostics
                    );
                    let queued = std::mem::take(&mut self.queued_maps);
                    self.close_env();
                    self.env = Some(EnvState::new(env));
                    for path in queued {
                        self.open_map(ctx, &path);
                    }
                }
                Err(error) => self.errors.push(error),
            }
        }
        let mut index = 0;
        while index < self.map_loading.len() {
            let Some(result) = self.map_loading[index].poll() else {
                index += 1;
                continue;
            };
            let loading = self.map_loading.remove(index);
            match result {
                Ok(doc) => {
                    println!(
                        "loaded {} ({}) in {:.2?}",
                        loading.path.display(),
                        doc.map().size(),
                        loading.started.elapsed()
                    );
                    self.tabs.push(MapTab::new(doc));
                    self.active = self.tabs.len() - 1;
                }
                Err(error) => self.errors.push(error),
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |modifiers, key| {
            ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(modifiers, key)))
        };
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        // Shifted ones first: Ctrl+O also matches Ctrl+Shift+O.
        if pressed(ctrl_shift, Key::O) && self.env.is_some() {
            self.available = Some(String::new());
        }
        if pressed(Modifiers::COMMAND, Key::O) {
            self.open_dialog(ctx);
        }
        if pressed(ctrl_shift, Key::W) {
            self.close_all();
        }
        if pressed(Modifiers::COMMAND, Key::W) {
            self.close_tab(self.active);
        }
        if pressed(Modifiers::COMMAND, Key::Q) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if self.env.is_some() {
            for (_, path, key, _) in LAYERS {
                if pressed(Modifiers::COMMAND, key) {
                    self.visibility.toggle(path);
                }
            }
        }
        if pressed(Modifiers::COMMAND, Key::Num0) {
            self.multi_z = !self.multi_z;
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui
                    .add(egui::Button::new("Open...").shortcut_text("Ctrl+O"))
                    .on_hover_text("Open an environment (.dme) or a map (.dmm)")
                    .clicked()
                {
                    self.open_dialog(&ctx);
                }
                if ui
                    .add_enabled(
                        self.env.is_some(),
                        egui::Button::new("Open Available Map...").shortcut_text("Ctrl+Shift+O"),
                    )
                    .clicked()
                {
                    self.available = Some(String::new());
                }
                ui.separator();
                if ui
                    .add_enabled(
                        !self.tabs.is_empty(),
                        egui::Button::new("Close").shortcut_text("Ctrl+W"),
                    )
                    .clicked()
                {
                    self.close_tab(self.active);
                }
                if ui
                    .add_enabled(
                        !self.tabs.is_empty(),
                        egui::Button::new("Close All").shortcut_text("Ctrl+Shift+W"),
                    )
                    .clicked()
                {
                    self.close_all();
                }
                if ui
                    .add_enabled(self.env.is_some(), egui::Button::new("Close Environment"))
                    .clicked()
                {
                    self.close_env();
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Exit").shortcut_text("Ctrl+Q"))
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("View", |ui| {
                let has_env = self.env.is_some();
                for (label, path, _, shortcut) in LAYERS {
                    let shown = self.visibility.is_visible(path);
                    if ui
                        .add_enabled(has_env, check_item(label, shown).shortcut_text(shortcut))
                        .clicked()
                    {
                        self.visibility.toggle(path);
                    }
                }
                if ui
                    .add_enabled(has_env, egui::Button::new("Show All"))
                    .clicked()
                {
                    self.visibility.clear();
                }
                ui.separator();
                if ui
                    .add(check_item("Multi-Z Rendering", self.multi_z).shortcut_text("Ctrl+0"))
                    .on_hover_text("Draw the z-levels below the current one, darkened")
                    .clicked()
                {
                    self.multi_z = !self.multi_z;
                }
            });
            ui.menu_button("Window", |ui| {
                if ui
                    .button("Reset Layout")
                    .on_hover_text("Put the panels back at their default sizes and text sizes")
                    .clicked()
                {
                    self.reset_layout();
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some(tab) = self.tabs.get(self.active) {
                    ui.weak(format!("{:.1} ms", self.frame_ms))
                        .on_hover_text(format!("{} quads drawn", tab.quads_drawn));
                }
                if let Some(loading) = &self.env_loading {
                    ui.spinner();
                    ui.label(format!("Loading {}...", file_name(&loading.path)));
                } else if let Some(env) = &self.env {
                    ui.label(env.name())
                        .on_hover_text(env.env.dme().display().to_string());
                }
            });
        });
    }

    fn reset_layout(&mut self) {
        self.layout += 1;
        self.tree_text.reset();
        self.prefabs_text.reset();
        self.vars_text.reset();
        self.inspector.reset_layout();
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        egui::ScrollArea::horizontal()
            .id_salt("tabs")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (index, tab) in self.tabs.iter().enumerate() {
                        let mut label = ui.selectable_label(index == self.active, tab.title());
                        if let Some(path) = tab.path() {
                            label = label.on_hover_text(path.display().to_string());
                        }
                        if label.clicked() {
                            self.active = index;
                        }
                        if label.middle_clicked()
                            || ui
                                .add(egui::Button::new("×").frame(false).small())
                                .on_hover_text("Close (Ctrl+W)")
                                .clicked()
                        {
                            close = Some(index);
                        }
                        ui.separator();
                    }
                    for loading in &self.map_loading {
                        ui.spinner();
                        ui.weak(file_name(&loading.path));
                        ui.separator();
                    }
                });
            });
        if let Some(index) = close {
            self.close_tab(index);
        }
    }

    fn available_maps_window(&mut self, ctx: &egui::Context) {
        let (Some(filter), Some(env)) = (&mut self.available, &mut self.env) else {
            return;
        };
        let mut open = true;
        let mut chosen = None;
        let root = env.env.root_dir().to_owned();
        egui::Window::new("Open Available Map")
            .open(&mut open)
            .default_size([500.0, 600.0])
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(filter)
                        .hint_text("Filter")
                        .desired_width(f32::INFINITY),
                )
                .request_focus();
                let filter = filter.to_lowercase();
                let maps: Vec<(PathBuf, String)> = env
                    .available_maps()
                    .iter()
                    .map(|path| {
                        let relative = path.strip_prefix(&root).unwrap_or(path);
                        (path.clone(), relative.display().to_string())
                    })
                    .filter(|(_, shown)| shown.to_lowercase().contains(&filter))
                    .collect();
                ui.weak(format!("{} maps", maps.len()));
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                if enter && maps.len() == 1 {
                    chosen = Some(maps[0].0.clone());
                }
                let row_height = ui.spacing().interact_size.y;
                egui::ScrollArea::vertical().auto_shrink(false).show_rows(
                    ui,
                    row_height,
                    maps.len(),
                    |ui, range| {
                        for (path, shown) in &maps[range] {
                            if ui.selectable_label(false, shown).clicked() {
                                chosen = Some(path.clone());
                            }
                        }
                    },
                );
            });
        if let Some(path) = chosen {
            self.available = None;
            self.open_map(ctx, &path);
        } else if !open || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.available = None;
        }
    }

    fn errors_window(&mut self, ctx: &egui::Context) {
        let Some(error) = self.errors.first().cloned() else {
            return;
        };
        let mut dismissed = false;
        egui::Modal::new(egui::Id::unique("error")).show(ctx, |ui| {
            ui.set_max_width(500.0);
            ui.heading("Error");
            ui.label(error);
            if ui.button("OK").clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                dismissed = true;
            }
        });
        if dismissed {
            self.errors.remove(0);
        }
    }

    fn update_title(&mut self, ctx: &egui::Context) {
        let mut title = "SleepyDMM".to_owned();
        if let Some(env) = &self.env {
            title = format!("{title} - {}", env.name());
        }
        if let Some(tab) = self.tabs.get(self.active) {
            title = format!("{title} - {}", tab.title());
        }
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn run_bench(&mut self, ctx: &egui::Context, dt: Duration) {
        let Some(bench) = &mut self.bench else { return };
        ctx.request_repaint();
        let Some(tab) = self.tabs.get_mut(self.active) else {
            return;
        };
        if tab.building {
            bench.phase_start = None;
            return;
        }
        let start = *bench.phase_start.get_or_insert_with(Instant::now);
        let elapsed = start.elapsed();
        if elapsed > BENCH_WARMUP {
            bench.frames.push(dt.as_secs_f32() * 1000.0);
        }
        if elapsed > BENCH_WARMUP + Duration::from_secs_f32(bench.secs) {
            let mut frames = std::mem::take(&mut bench.frames);
            frames.sort_by(f32::total_cmp);
            let avg = frames.iter().sum::<f32>() / frames.len() as f32;
            let p99 = frames[(frames.len() * 99 / 100).min(frames.len() - 1)];
            println!(
                "bench [{}]: {} frames, avg {avg:.2} ms ({:.0} fps), p99 {p99:.2} ms, {} quads/frame",
                BENCH_PHASES[bench.phase],
                frames.len(),
                1000.0 / avg,
                tab.quads_drawn,
            );
            bench.phase += 1;
            bench.phase_start = None;
            match bench.phase {
                1 => tab.zoom_to(0),
                _ => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            }
        }
    }
}

/// A menu item with a check mark when `on`.
fn check_item(label: &str, on: bool) -> egui::Button<'static> {
    let mark = if on { "✔" } else { "    " };
    egui::Button::new(format!("{mark} {label}"))
}

/// Lays out a panel's contents in exactly the space the panel has now, clipping anything wider.
///
/// egui grows a panel to fit its contents, and contents that size themselves from the available
/// width grow it again every frame. Panels should only change size when the user drags them.
fn fixed_panel_contents<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let rect = ui.available_rect_before_wrap();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("fixed_panel_contents")
            .max_rect(rect)
            .layout(*ui.layout()),
    );
    child.shrink_clip_rect(rect);
    let result = add(&mut child);
    ui.advance_cursor_after_rect(rect);
    result
}

/// [`fixed_panel_contents`] with the panel's own text size, which Ctrl+wheel over it changes.
/// `add` gets the text scale, to size icons to match.
fn scaled_panel_contents<R>(
    ui: &mut egui::Ui,
    text: &mut PanelText,
    add: impl FnOnce(&mut egui::Ui, f32) -> R,
) -> R {
    fixed_panel_contents(ui, |ui| {
        text.apply(ui, ui.max_rect());
        add(ui, text.scale)
    })
}

impl eframe::App for SleepyApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let dt = now - self.last_frame;
        self.last_frame = now;
        self.frame_ms = self.frame_ms * 0.9 + dt.as_secs_f32() * 1000.0 * 0.1;

        self.poll_loading(&ctx);
        self.shortcuts(&ctx);
        if self.env_loading.is_some() || !self.map_loading.is_empty() {
            // Keep spinners turning.
            ctx.request_repaint_after(Duration::from_millis(50));
        }

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));

        egui::Panel::left(("environment", self.layout))
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| {
                scaled_panel_contents(ui, &mut self.tree_text, |ui, scale| match &mut self.env {
                    Some(env) => self.tree.show(
                        ui,
                        env,
                        &mut self.visibility,
                        &mut self.selected_type,
                        scale,
                    ),
                    None if self.env_loading.is_some() => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Loading environment...");
                        });
                    }
                    None => {
                        ui.label("No environment loaded.");
                        ui.label("File > Open... (Ctrl+O) a .dme to begin.");
                    }
                })
            });

        egui::Panel::right(("inspector", self.layout))
            .resizable(true)
            .default_size(340.0)
            .show(ui, |ui| {
                fixed_panel_contents(ui, |ui| {
                    let Some(env) = &mut self.env else {
                        return;
                    };
                    let half = ui.available_height() / 2.0;
                    egui::Panel::top(("prefabs", self.layout))
                        .resizable(true)
                        .default_size(half)
                        .show(ui, |ui| {
                            scaled_panel_contents(ui, &mut self.prefabs_text, |ui, scale| {
                                self.inspector.show_prefabs(
                                    ui,
                                    env,
                                    &self.tabs,
                                    self.selected_type.as_deref(),
                                    scale,
                                );
                            })
                        });
                    egui::CentralPanel::default_margins().show(ui, |ui| {
                        scaled_panel_contents(ui, &mut self.vars_text, |ui, _| {
                            self.inspector.show_vars(ui, env);
                        })
                    });
                })
            });

        egui::CentralPanel::default_margins().show(ui, |ui| {
            if !self.tabs.is_empty() || !self.map_loading.is_empty() {
                self.tab_bar(ui);
                ui.separator();
            }
            let active = self.active;
            let has_env = self.env.is_some();
            match (self.tabs.get_mut(active), &mut self.env) {
                (Some(tab), Some(env)) => tab.show(ui, env, &self.visibility, self.multi_z),
                _ if has_env => {
                    ui.centered_and_justified(|ui| {
                        ui.label("Open a map: File > Open... (Ctrl+O) or Open Available Map (Ctrl+Shift+O).");
                    });
                }
                _ => {}
            }
        });

        self.available_maps_window(&ctx);
        self.errors_window(&ctx);
        self.update_title(&ctx);
        self.run_bench(&ctx, dt);
    }
}
