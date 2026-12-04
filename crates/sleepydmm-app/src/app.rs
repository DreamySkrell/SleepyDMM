//! The editor window: menus, panels, map tabs, and loading on background threads.
//!
//! As in StrongDMM, an environment (`.dme`) is opened first and maps are opened in it; opening
//! another environment closes the maps. Closing a modified map (or the environment, or the app)
//! asks whether to save it first.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers};
use sleepydmm_core::Document;
use sleepydmm_core::clipboard::Clipboard;
use sleepydmm_core::env::Environment;
use sleepydmm_core::map::{Coord3, format_prefab};
use sleepydmm_core::map_size::{new_map, resize};
use sleepydmm_core::search::{AtomQuery, Query};
use sleepydmm_core::tools::{Tool, ToolChoice};
use sleepydmm_core::var_edit::sanitize_document;
use sleepydmm_core::view::{AtomFilter, Visibility};

use crate::env_state::{EnvState, file_name};
use crate::filters::{self, Preset};
use crate::inspector::Inspector;
use crate::map_tab::{EditInput, MapTab, TabOutput, TileAction};
use crate::panel_text::PanelText;
use crate::replace_base::ReplaceBaseDialog;
use crate::search_panel::SearchPanel;
use crate::settings::{Settings, push_recent};
use crate::tree::{EnvTree, TreeAction, open_in_vscode};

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

/// The main visibility filters (View menu, filters panel): name, path, shortcut key.
const LAYERS: [(&str, &str, Key, &str); 4] = [
    ("Areas", "/area", Key::Num1, "Ctrl+1"),
    ("Turfs", "/turf", Key::Num2, "Ctrl+2"),
    ("Objects", "/obj", Key::Num3, "Ctrl+3"),
    ("Mobs", "/mob", Key::Num4, "Ctrl+4"),
];

/// What the map shows at startup, always (filters aren't saved): everything but areas, which are
/// usually placed last.
fn start_visibility() -> Visibility {
    let mut visibility = Visibility::new();
    visibility.show_all_except(&filters::HIDDEN_BY_DEFAULT);
    visibility
}

/// The preset filters: the main ones (the View menu's), and the codebase config's.
fn presets(env: &EnvState) -> (Vec<Preset>, Vec<Preset>) {
    let main = LAYERS
        .iter()
        .map(|&(name, path, _, shortcut)| Preset {
            name: name.to_owned(),
            paths: vec![path.to_owned()],
            shortcut: Some(shortcut),
        })
        .collect();
    let config = env.config.iter().flat_map(|config| &config.filters);
    let extra = config
        .map(|filter| Preset {
            name: filter.name.clone(),
            paths: filter.paths.clone(),
            shortcut: None,
        })
        .collect();
    (main, extra)
}

/// Tool hotkeys: StrongDMM's 1 Add, 2 Fill, 3 Select, 4 Move, and ours for the tools it has none
/// for.
const TOOL_KEYS: [(Tool, Key, &str); 7] = [
    (Tool::Add, Key::Num1, "1"),
    (Tool::Fill, Key::Num2, "2"),
    (Tool::Select, Key::Num3, "3"),
    (Tool::Move, Key::Num4, "4"),
    (Tool::Pick, Key::Num5, "5"),
    (Tool::Delete, Key::Num6, "6"),
    (Tool::Replace, Key::Num7, "7"),
];

/// Held down, switches to Pick until released (5 switches for good).
const HOLD_PICK: Key = Key::S;

/// The tabs of the top right panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopRight {
    Prefabs,
    Search,
}

/// The map size window: for a new map, or for resizing the tab with this id.
struct SizeDialog {
    resize: Option<u64>,
    size: [i32; 3],
}

/// Something that closes maps, waiting for the unsaved-changes dialog.
#[derive(Debug, Clone, PartialEq)]
enum CloseAction {
    /// The tab with this id.
    Tab(u64),
    All,
    Env,
    /// Load another environment, which closes the maps.
    LoadEnv(PathBuf),
    Exit,
}

/// A close waiting for the user to save or drop the modified maps it would close.
struct PendingClose {
    action: CloseAction,
    /// Ids of the modified tabs.
    tabs: Vec<u64>,
}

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
    search: SearchPanel,
    top_right: TopRight,
    selected_type: Option<String>,
    /// Copied tiles, shared by all maps.
    clipboard: Option<Clipboard>,
    tool: ToolChoice,
    pending_close: Option<PendingClose>,
    /// The user chose to exit without saving: don't ask again.
    exit_confirmed: bool,
    errors: Vec<String>,
    /// The "Open Available Map" window, with its filter text, when open.
    available: Option<String>,
    /// The New Map or Resize window, when open.
    size_dialog: Option<SizeDialog>,
    replace_base: Option<ReplaceBaseDialog>,
    /// Remove vars equal to their type's value before saving (StrongDMM's "sanitize variables").
    sanitize: bool,
    title: String,
    bench: Option<Bench>,
    last_frame: Instant,
    frame_ms: f32,
    /// Salts the panel ids; Window > Reset Layout bumps it so panels start over at their default
    /// sizes.
    layout: u32,
    /// The Help > About window is open.
    about: bool,
    /// What is saved between runs; the parts kept elsewhere are copied in by `eframe::App::save`.
    settings: Settings,
    /// Text sizes of the side panels (Ctrl+wheel over a panel).
    tree_text: PanelText,
    filters_text: PanelText,
    prefabs_text: PanelText,
    vars_text: PanelText,
}

impl SleepyApp {
    /// Starts with the saved settings from `storage`. Without `dme`, reopens the last session's
    /// environment and maps if the settings say so.
    pub fn new(
        ctx: &egui::Context,
        storage: Option<&dyn eframe::Storage>,
        dme: Option<PathBuf>,
        maps: Vec<PathBuf>,
        bench: Option<Bench>,
    ) -> SleepyApp {
        // A benchmark starts from the defaults, so its numbers don't depend on saved settings.
        let settings: Settings = storage
            .filter(|_| bench.is_none())
            .and_then(|storage| eframe::get_value(storage, eframe::APP_KEY))
            .unwrap_or_default();
        let mut app = SleepyApp {
            env: None,
            env_loading: None,
            map_loading: Vec::new(),
            queued_maps: Vec::new(),
            tabs: Vec::new(),
            active: 0,
            visibility: start_visibility(),
            multi_z: settings.multi_z,
            tree: EnvTree::default(),
            inspector: Inspector::default(),
            search: SearchPanel::default(),
            top_right: TopRight::Prefabs,
            selected_type: None,
            clipboard: None,
            tool: ToolChoice::new(Tool::Add),
            pending_close: None,
            exit_confirmed: false,
            errors: Vec::new(),
            available: None,
            size_dialog: None,
            replace_base: None,
            sanitize: settings.sanitize,
            title: String::new(),
            bench,
            last_frame: Instant::now(),
            frame_ms: 0.0,
            layout: settings.layout,
            about: false,
            tree_text: PanelText::new(1.5),
            filters_text: PanelText::new(1.5),
            prefabs_text: PanelText::new(2.0),
            vars_text: PanelText::new(1.0),
            settings,
        };
        app.tree.visibility_mode = app.settings.tree_checkboxes;
        app.search.by_area = app.settings.search_by_area;
        app.search.by_type = app.settings.search_by_type;
        app.inspector.set_vars_view(app.settings.vars.clone());
        app.tree_text.scale = app.settings.tree_text;
        app.filters_text.scale = app.settings.filters_text;
        app.prefabs_text.scale = app.settings.prefabs_text;
        app.vars_text.scale = app.settings.vars_text;

        let mut maps = maps;
        match dme {
            Some(dme) => app.load_env(ctx, &dme),
            None if app.settings.reopen => {
                if let Some(last) = app.settings.recent_envs.first().cloned()
                    && last.is_file()
                {
                    app.load_env(ctx, &last);
                    let open = app.settings.open_maps.iter().filter(|m| m.is_file());
                    maps.splice(0..0, open.cloned());
                }
            }
            None => {}
        }
        for map in maps {
            app.open_map(ctx, &map);
        }
        app
    }

    /// Copies what is kept elsewhere into the settings, to save them.
    fn sync_settings(&mut self) {
        let settings = &mut self.settings;
        settings.open_maps = self
            .tabs
            .iter()
            .filter_map(|tab| tab.path().map(Path::to_owned))
            .collect();
        settings.sanitize = self.sanitize;
        settings.multi_z = self.multi_z;
        settings.tree_checkboxes = self.tree.visibility_mode;
        settings.search_by_area = self.search.by_area;
        settings.search_by_type = self.search.by_type;
        settings.vars = self.inspector.vars_view();
        settings.tree_text = self.tree_text.scale;
        settings.filters_text = self.filters_text.scale;
        settings.prefabs_text = self.prefabs_text.scale;
        settings.vars_text = self.vars_text.scale;
        settings.layout = self.layout;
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
        // View settings outlive the environment: they are saved between runs too.
        let checkboxes = self.tree.visibility_mode;
        let (by_area, by_type) = (self.search.by_area, self.search.by_type);
        self.tree = EnvTree::default();
        self.tree.visibility_mode = checkboxes;
        self.inspector.reset();
        self.search = SearchPanel::default();
        self.search.by_area = by_area;
        self.search.by_type = by_type;
        self.selected_type = None;
        self.available = None;
        self.size_dialog = None;
        self.replace_base = None;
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
            self.request_close(ctx, CloseAction::LoadEnv(path.to_owned()));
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

    /// Does `action`, first asking whether to save the modified maps it would close.
    fn request_close(&mut self, ctx: &egui::Context, action: CloseAction) {
        let tabs: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tab| match &action {
                CloseAction::Tab(id) => tab.id() == *id,
                _ => true,
            })
            .filter(|tab| tab.doc.is_modified())
            .map(MapTab::id)
            .collect();
        if tabs.is_empty() {
            self.close_now(ctx, action);
        } else {
            self.pending_close = Some(PendingClose { action, tabs });
        }
    }

    fn close_now(&mut self, ctx: &egui::Context, action: CloseAction) {
        match action {
            CloseAction::Tab(id) => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.id() == id) {
                    self.close_tab(index);
                }
            }
            CloseAction::All => self.close_all(),
            CloseAction::Env => self.close_env(),
            CloseAction::LoadEnv(path) => self.load_env(ctx, &path),
            CloseAction::Exit => {
                self.exit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// The "save changes?" dialog for a pending close.
    fn unsaved_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_close else {
            return;
        };
        let names: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| pending.tabs.contains(&tab.id()))
            .map(|tab| tab.title().trim_end_matches('*').to_owned())
            .collect();
        let mut choice = None;
        egui::Modal::new(egui::Id::unique("unsaved")).show(ctx, |ui| {
            ui.set_max_width(500.0);
            ui.heading("Unsaved changes");
            ui.label("Save the changes to these maps?");
            for name in &names {
                ui.monospace(name);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(true);
                }
                if ui.button("Don't Save").clicked() {
                    choice = Some(false);
                }
                if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(Key::Escape)) {
                    self.pending_close = None;
                }
            });
        });
        let Some(save) = choice else { return };
        let pending = self.pending_close.take().expect("checked above");
        if save {
            for id in &pending.tabs {
                let Some(index) = self.tabs.iter().position(|tab| tab.id() == *id) else {
                    continue;
                };
                if !self.save_tab(index, false) {
                    // Cancelled or failed: close nothing.
                    return;
                }
            }
        }
        self.close_now(ctx, pending.action);
    }

    /// Saves a tab to its file, asking for one if it has none or `ask` is set. Returns false if
    /// the user cancelled or saving failed.
    fn save_tab(&mut self, index: usize, ask: bool) -> bool {
        let Some(tab) = self.tabs.get_mut(index) else {
            return false;
        };
        let path = match tab.path() {
            Some(path) if !ask => path.to_owned(),
            current => {
                let mut dialog = rfd::FileDialog::new()
                    .set_title("Save map")
                    .add_filter("Map", &["dmm"]);
                if let Some(dir) = current.and_then(Path::parent) {
                    dialog = dialog.set_directory(dir);
                } else if let Some(env) = &self.env {
                    dialog = dialog.set_directory(env.env.root_dir());
                }
                if let Some(name) = current.and_then(Path::file_name) {
                    dialog = dialog.set_file_name(name.to_string_lossy());
                }
                match dialog.save_file() {
                    Some(path) => path,
                    None => return false,
                }
            }
        };
        if self.sanitize
            && let Some(env) = &self.env
        {
            tab.tools.end_stroke(&mut tab.doc);
            let result = sanitize_document(&mut tab.doc, &env.env);
            if let Some(error) = tab.changed(result) {
                self.errors.push(error);
                return false;
            }
        }
        match tab.save_as(&path) {
            Ok(()) => {
                push_recent(&mut self.settings.recent_maps, &path);
                true
            }
            Err(error) => {
                self.errors.push(error);
                false
            }
        }
    }

    fn save_all(&mut self) {
        for index in 0..self.tabs.len() {
            if self.tabs[index].doc.is_modified() && !self.save_tab(index, false) {
                return;
            }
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
                    push_recent(&mut self.settings.recent_envs, &loading.path);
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
                    push_recent(&mut self.settings.recent_maps, &loading.path);
                    self.tabs.push(MapTab::new(doc));
                    self.active = self.tabs.len() - 1;
                }
                Err(error) => self.errors.push(error),
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Checked before anything can take the keyboard, so a release is never missed.
        if self.tool.is_held() && !ctx.input(|i| i.key_down(HOLD_PICK)) {
            self.tool.release();
        }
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
            self.request_close(ctx, CloseAction::All);
        }
        if pressed(Modifiers::COMMAND, Key::W)
            && let Some(tab) = self.tabs.get(self.active)
        {
            self.request_close(ctx, CloseAction::Tab(tab.id()));
        }
        if pressed(ctrl_shift, Key::S) {
            self.save_all();
        }
        if pressed(Modifiers::COMMAND, Key::S) {
            self.save_tab(self.active, false);
        }
        if (pressed(ctrl_shift, Key::Z) || pressed(Modifiers::COMMAND, Key::Y))
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            tab.redo();
        }
        if pressed(Modifiers::COMMAND, Key::Z)
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            tab.undo();
        }
        for (tool, key, _) in TOOL_KEYS {
            if pressed(Modifiers::NONE, key) {
                self.tool.choose(tool);
            }
        }
        // After Ctrl+S and Ctrl+Shift+S, which also match.
        if pressed(Modifiers::NONE, HOLD_PICK) {
            self.tool.hold(Tool::Pick);
        }
        // egui turns Ctrl+C, Ctrl+X and Ctrl+V into events of their own. Ctrl+V comes only when
        // the system clipboard has something on it, which is why copying puts text there.
        let (copy, cut, paste) = ctx.input(|i| {
            let has = |f: fn(&egui::Event) -> bool| i.events.iter().any(f);
            (
                has(|e| matches!(e, egui::Event::Copy)),
                has(|e| matches!(e, egui::Event::Cut)),
                has(|e| matches!(e, egui::Event::Paste(_) | egui::Event::PasteImage(_))),
            )
        });
        let actions = [
            (copy, TileAction::Copy),
            (cut, TileAction::Cut),
            (paste, TileAction::Paste),
            (pressed(Modifiers::NONE, Key::Delete), TileAction::Delete),
            (pressed(Modifiers::COMMAND, Key::D), TileAction::Deselect),
        ];
        for (on, action) in actions {
            if on {
                self.tile_action(ctx, action);
            }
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
        // Shifted first: F3 also matches Shift+F3.
        for (modifiers, step) in [(Modifiers::SHIFT, -1), (Modifiers::NONE, 1)] {
            if pressed(modifiers, Key::F3)
                && let Some(tab) = self.tabs.get_mut(self.active)
                && let Some(env) = &self.env
            {
                self.search.step(tab, &env.env, step);
            }
        }
    }

    /// Copy, cut, paste, delete or deselect on the active map.
    fn tile_action(&mut self, ctx: &egui::Context, action: TileAction) {
        let (Some(tab), Some(env)) = (self.tabs.get_mut(self.active), &self.env) else {
            return;
        };
        let edit = EditInput {
            visibility: &self.visibility,
            multi_z: self.multi_z,
            prefab: self.inspector.selected_prefab.as_ref(),
            clipboard: self.clipboard.as_ref(),
        };
        let output = tab.tile_action(action, None, &edit, env);
        self.take_output(ctx, output);
    }

    /// Acts on what a map tab did: picked atoms, copied tiles, tool changes, errors.
    fn take_output(&mut self, ctx: &egui::Context, output: TabOutput) {
        if let Some(atom) = output.picked {
            if let Some(env) = &self.env {
                self.tree.reveal(env, &atom.prefab.path);
            }
            self.selected_type = Some(atom.prefab.path.clone());
            if let Some(tab) = self.tabs.get(self.active) {
                self.inspector.pick(tab.id(), atom);
            }
        }
        if let Some(copied) = output.copied {
            ctx.copy_text(copied.to_text());
            self.clipboard = Some(copied);
        }
        if let Some(tool) = output.tool {
            self.tool.choose(tool);
        }
        if let Some(query) = output.search {
            self.search.search(query);
            self.top_right = TopRight::Search;
        }
        if let Some(path) = output.replace_base {
            self.open_replace_base(path);
        }
        self.errors.extend(output.error);
    }

    fn open_replace_base(&mut self, path: String) {
        if self.tabs.is_empty() {
            self.errors
                .push("Open a map to replace types on it".to_owned());
        } else {
            self.replace_base = Some(ReplaceBaseDialog::new(path));
        }
    }

    fn replace_base_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.replace_base else {
            return;
        };
        let (Some(tab), Some(env)) = (self.tabs.get_mut(self.active), &mut self.env) else {
            // The last map was closed.
            self.replace_base = None;
            return;
        };
        let (open, error) = dialog.show(ctx, tab, env);
        if !open {
            self.replace_base = None;
        }
        self.errors.extend(error);
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui
                    .add_enabled(self.env.is_some(), egui::Button::new("New Map..."))
                    .on_hover_text("A new map filled with the default turf and area")
                    .clicked()
                {
                    self.size_dialog = Some(SizeDialog {
                        resize: None,
                        size: [255, 255, 1],
                    });
                }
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
                self.recent_menus(ui);
                ui.separator();
                let has_tab = !self.tabs.is_empty();
                if ui
                    .add_enabled(has_tab, egui::Button::new("Save").shortcut_text("Ctrl+S"))
                    .clicked()
                {
                    self.save_tab(self.active, false);
                }
                if ui
                    .add_enabled(has_tab, egui::Button::new("Save As..."))
                    .clicked()
                {
                    self.save_tab(self.active, true);
                }
                if ui
                    .add_enabled(
                        has_tab,
                        egui::Button::new("Save All").shortcut_text("Ctrl+Shift+S"),
                    )
                    .clicked()
                {
                    self.save_all();
                }
                if ui
                    .add(check_item("Sanitize Variables on Save", self.sanitize))
                    .on_hover_text(
                        "Before saving, remove vars set to their type's value (its own undo step)",
                    )
                    .clicked()
                {
                    self.sanitize = !self.sanitize;
                }
                ui.separator();
                if ui
                    .add_enabled(has_tab, egui::Button::new("Close").shortcut_text("Ctrl+W"))
                    .clicked()
                {
                    let id = self.tabs[self.active].id();
                    self.request_close(&ctx, CloseAction::Tab(id));
                }
                if ui
                    .add_enabled(
                        has_tab,
                        egui::Button::new("Close All").shortcut_text("Ctrl+Shift+W"),
                    )
                    .clicked()
                {
                    self.request_close(&ctx, CloseAction::All);
                }
                if ui
                    .add_enabled(self.env.is_some(), egui::Button::new("Close Environment"))
                    .clicked()
                {
                    self.request_close(&ctx, CloseAction::Env);
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Exit").shortcut_text("Ctrl+Q"))
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            ui.menu_button("Edit", |ui| {
                let tab = self.tabs.get_mut(self.active);
                let (undo, redo) = match &tab {
                    Some(tab) => (
                        tab.doc.undo_name().map(str::to_owned),
                        tab.doc.redo_name().map(str::to_owned),
                    ),
                    None => (None, None),
                };
                let label = |action: &str, name: &Option<String>| match name {
                    Some(name) => format!("{action} {name}"),
                    None => action.to_owned(),
                };
                let undo_button = egui::Button::new(label("Undo", &undo)).shortcut_text("Ctrl+Z");
                let redo_button =
                    egui::Button::new(label("Redo", &redo)).shortcut_text("Ctrl+Shift+Z");
                let has_tab = tab.is_some();
                if let Some(tab) = tab {
                    if ui.add_enabled(undo.is_some(), undo_button).clicked() {
                        tab.undo();
                    }
                    if ui.add_enabled(redo.is_some(), redo_button).clicked() {
                        tab.redo();
                    }
                } else {
                    ui.add_enabled(false, undo_button);
                    ui.add_enabled(false, redo_button);
                }
                ui.separator();
                let actions = [
                    ("Copy", "Ctrl+C", TileAction::Copy, has_tab),
                    ("Cut", "Ctrl+X", TileAction::Cut, has_tab),
                    (
                        "Paste",
                        "Ctrl+V",
                        TileAction::Paste,
                        has_tab && self.clipboard.is_some(),
                    ),
                    ("Delete", "Delete", TileAction::Delete, has_tab),
                    ("Deselect", "Ctrl+D", TileAction::Deselect, has_tab),
                ];
                for (label, shortcut, action, enabled) in actions {
                    if ui
                        .add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
                        .on_hover_text(
                            "On the selection (Select tool), or else the tile last under the mouse",
                        )
                        .clicked()
                    {
                        self.tile_action(&ctx, action);
                    }
                }
            });
            ui.menu_button("Map", |ui| {
                let tab = self.tabs.get(self.active);
                if ui
                    .add_enabled(tab.is_some(), egui::Button::new("Resize..."))
                    .on_hover_text("Change the map's size")
                    .clicked()
                    && let Some(tab) = tab
                {
                    let size = tab.doc.map().size();
                    self.size_dialog = Some(SizeDialog {
                        resize: Some(tab.id()),
                        size: [size.x, size.y, size.z],
                    });
                }
            });
            ui.menu_button("View", |ui| {
                let has_env = self.env.is_some();
                for (name, path, _, shortcut) in LAYERS {
                    let shown = self.visibility.is_visible(path);
                    let item = check_item(&format!("Show {name}"), shown).shortcut_text(shortcut);
                    if ui.add_enabled(has_env, item).clicked() {
                        self.visibility.toggle(path);
                    }
                }
                ui.add_enabled_ui(has_env, |ui| {
                    filters::show_all_buttons(ui, &mut self.visibility);
                });
                ui.separator();
                match self.tabs.get_mut(self.active) {
                    Some(tab) => tab.focus_buttons(ui),
                    None => {
                        ui.add_enabled(false, egui::Button::new("Focus on Selection"));
                        ui.add_enabled(false, egui::Button::new("Clear Focus"));
                    }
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
            ui.menu_button("Help", |ui| {
                if ui.button("About").clicked() {
                    self.about = true;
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

    /// The environment tree, or what to do without one.
    fn tree_panel(&mut self, ui: &mut egui::Ui) {
        let mut replace = None;
        scaled_panel_contents(ui, &mut self.tree_text, |ui, scale| match &mut self.env {
            Some(env) => {
                let action = self.tree.show(
                    ui,
                    env,
                    &mut self.visibility,
                    &mut self.selected_type,
                    scale,
                );
                match action {
                    Some(TreeAction::Find(path, types)) => {
                        self.search.search(Query::Atoms(AtomQuery {
                            path,
                            types,
                            var: None,
                        }));
                        self.top_right = TopRight::Search;
                    }
                    Some(TreeAction::OpenDefinition(file, line)) => {
                        if let Err(error) = open_in_vscode(&file, line) {
                            self.errors.push(error);
                        }
                    }
                    Some(TreeAction::ReplaceBase(path)) => replace = Some(path),
                    None => {}
                }
            }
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
        });
        if let Some(path) = replace {
            self.open_replace_base(path);
        }
    }

    /// File > Recent Environments and Recent Maps (those under the environment's folder), and
    /// whether to reopen the last session at startup.
    fn recent_menus(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let envs = self.settings.recent_envs.clone();
        ui.add_enabled_ui(!envs.is_empty(), |ui| {
            ui.menu_button("Recent Environments", |ui| {
                for dme in &envs {
                    if ui
                        .button(dme.display().to_string())
                        .on_hover_text("Load this environment (closes the maps)")
                        .clicked()
                    {
                        self.request_close(&ctx, CloseAction::LoadEnv(dme.clone()));
                    }
                }
            });
        });
        let root = self.env.as_ref().map(|env| env.env.root_dir().to_owned());
        let maps: Vec<PathBuf> = match &root {
            Some(root) => self
                .settings
                .recent_maps
                .iter()
                .filter(|map| map.starts_with(root))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        ui.add_enabled_ui(!maps.is_empty(), |ui| {
            ui.menu_button("Recent Maps", |ui| {
                for map in &maps {
                    let name = match &root {
                        Some(root) => map.strip_prefix(root).unwrap_or(map),
                        None => map,
                    };
                    if ui.button(name.display().to_string()).clicked() {
                        self.open_map(&ctx, map);
                    }
                }
            });
        });
        if ui
            .add(check_item(
                "Reopen Last Session at Startup",
                self.settings.reopen,
            ))
            .on_hover_text("Load the last environment and the maps that were open")
            .clicked()
        {
            self.settings.reopen = !self.settings.reopen;
        }
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        egui::Window::new("About SleepyDMM")
            .open(&mut self.about)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.heading(format!("SleepyDMM {}", env!("CARGO_PKG_VERSION")));
                ui.label("A map editor for Space Station 13 .dmm maps.");
                ui.label(format!("License: {}", env!("CARGO_PKG_LICENSE")));
            });
    }

    fn reset_layout(&mut self) {
        self.layout += 1;
        self.tree_text.reset();
        self.filters_text.reset();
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
            let id = self.tabs[index].id();
            self.request_close(ui.ctx(), CloseAction::Tab(id));
        }
    }

    /// The tool buttons and what they place.
    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tool, _, key) in TOOL_KEYS {
                if ui
                    .selectable_label(
                        self.tool.current() == tool,
                        format!("{key} {}", tool.name()),
                    )
                    .on_hover_text(format!("{} ({key})\n{}", tool.name(), tool.help()))
                    .clicked()
                {
                    self.tool.choose(tool);
                }
            }
            ui.separator();
            match &self.inspector.selected_prefab {
                Some(prefab) => {
                    ui.weak("Placing:");
                    ui.monospace(format_prefab(prefab));
                }
                None => {
                    ui.weak("Select a type or prefab to place.");
                }
            }
        });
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

    /// The New Map / Resize window.
    fn size_window(&mut self, ctx: &egui::Context) {
        let (Some(dialog), Some(env)) = (&mut self.size_dialog, &self.env) else {
            return;
        };
        let resizing = dialog
            .resize
            .and_then(|id| self.tabs.iter().position(|tab| tab.id() == id));
        if dialog.resize.is_some() && resizing.is_none() {
            // Its tab was closed.
            self.size_dialog = None;
            return;
        }
        let mut open = true;
        let mut done = false;
        let title = if resizing.is_some() {
            "Resize Map"
        } else {
            "New Map"
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                egui::Grid::new("size").show(ui, |ui| {
                    for (label, value) in ["Width (X)", "Height (Y)", "Levels (Z)"]
                        .into_iter()
                        .zip(&mut dialog.size)
                    {
                        ui.label(label);
                        ui.add(egui::DragValue::new(value).range(1..=4096));
                        ui.end_row();
                    }
                });
                let [x, y, z] = dialog.size;
                if let Some(index) = resizing {
                    let old = self.tabs[index].doc.map().size();
                    if x < old.x || y < old.y || z < old.z {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            "Tiles beyond the new size will be removed (undo brings them back).",
                        );
                    }
                    ui.weak(
                        "The map grows or shrinks at the top, the right and the last z-levels.",
                    );
                }
                ui.weak(format!(
                    "New tiles get {} and {}.",
                    env.defaults.turf.path, env.defaults.area.path
                ));
                let label = if resizing.is_some() {
                    "Resize"
                } else {
                    "Create"
                };
                if ui.button(label).clicked() {
                    done = true;
                }
            });
        if !open {
            self.size_dialog = None;
            return;
        }
        if !done {
            return;
        }
        let [x, y, z] = dialog.size;
        let size = Coord3::new(x, y, z);
        match resizing {
            Some(index) => {
                let tab = &mut self.tabs[index];
                tab.tools.end_stroke(&mut tab.doc);
                let result = tab.doc.apply("Resize Map", resize(size, &env.defaults));
                self.errors.extend(tab.changed(result));
                tab.set_z(tab.z);
            }
            None => match new_map(size, &env.defaults) {
                Ok(map) => {
                    self.tabs.push(MapTab::new(Document::new(map)));
                    self.active = self.tabs.len() - 1;
                }
                Err(error) => self.errors.push(format!("New map: {error}")),
            },
        }
        self.size_dialog = None;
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
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // A benchmark's maps aren't a session to come back to.
        if self.bench.is_some() {
            return;
        }
        self.sync_settings();
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let dt = now - self.last_frame;
        self.last_frame = now;
        self.frame_ms = self.frame_ms * 0.9 + dt.as_secs_f32() * 1000.0 * 0.1;

        self.poll_loading(&ctx);
        if ctx.input(|i| i.viewport().close_requested())
            && !self.exit_confirmed
            && self.tabs.iter().any(|tab| tab.doc.is_modified())
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.request_close(&ctx, CloseAction::Exit);
        }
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
                fixed_panel_contents(ui, |ui| {
                    if let Some(env) = &self.env {
                        let (main, extra) = presets(env);
                        egui::Panel::bottom(("filters", self.layout))
                            .resizable(true)
                            .default_size(ui.available_height() / 4.0)
                            .show(ui, |ui| {
                                scaled_panel_contents(ui, &mut self.filters_text, |ui, _| {
                                    filters::show(ui, &main, &extra, &mut self.visibility);
                                })
                            });
                    }
                    egui::CentralPanel::default_margins().show(ui, |ui| self.tree_panel(ui));
                })
            });

        let right = egui::Panel::right(("inspector", self.layout))
            .resizable(true)
            .default_size(340.0)
            .show(ui, |ui| {
                fixed_panel_contents(ui, |ui| {
                    let Some(env) = &mut self.env else {
                        return None;
                    };
                    self.inspector.sync(self.tabs.get(self.active));
                    let half = ui.available_height() / 2.0;
                    let mut output = TabOutput::default();
                    egui::Panel::top(("prefabs", self.layout))
                        .resizable(true)
                        .default_size(half)
                        .show(ui, |ui| {
                            scaled_panel_contents(ui, &mut self.prefabs_text, |ui, scale| {
                                ui.horizontal(|ui| {
                                    for (tab, label) in [
                                        (TopRight::Prefabs, "Prefabs"),
                                        (TopRight::Search, "Search"),
                                    ] {
                                        let selected = self.top_right == tab;
                                        let text = egui::RichText::new(label).strong();
                                        if ui.selectable_label(selected, text).clicked() {
                                            self.top_right = tab;
                                        }
                                    }
                                });
                                ui.separator();
                                match self.top_right {
                                    TopRight::Prefabs => {
                                        let error = self.inspector.show_prefabs(
                                            ui,
                                            env,
                                            &mut self.tabs,
                                            self.active,
                                            self.selected_type.as_deref(),
                                            scale,
                                        );
                                        output.error = error;
                                        output.search = self.inspector.search.take();
                                        output.replace_base = self.inspector.replace_base.take();
                                    }
                                    TopRight::Search => {
                                        output = self.search.show(
                                            ui,
                                            self.tabs.get_mut(self.active),
                                            self.inspector.selected_prefab.as_ref(),
                                            &env.env,
                                            &env.defaults,
                                        );
                                    }
                                }
                            })
                        });
                    egui::CentralPanel::default_margins().show(ui, |ui| {
                        scaled_panel_contents(ui, &mut self.vars_text, |ui, _| {
                            let tab = self.tabs.get_mut(self.active);
                            if let Some(error) = self.inspector.show_vars(ui, env, tab) {
                                self.errors.push(error);
                            }
                            if let Some(query) = self.inspector.search.take() {
                                output.search = Some(query);
                            }
                        })
                    });
                    Some(output)
                })
            });
        if let Some(output) = right.inner {
            self.take_output(&ctx, output);
        }

        egui::CentralPanel::default_margins().show(ui, |ui| {
            if !self.tabs.is_empty() || !self.map_loading.is_empty() {
                self.tab_bar(ui);
                ui.separator();
            }
            if !self.tabs.is_empty() {
                self.toolbar(ui);
                ui.separator();
            }
            let active = self.active;
            let has_env = self.env.is_some();
            // The search's filter applies to the map it searched: the current one.
            for (index, tab) in self.tabs.iter_mut().enumerate() {
                match &self.env {
                    Some(env) if index == active => {
                        let filter = self.search.atom_filter(tab, &env.env);
                        tab.set_atom_filter(filter);
                    }
                    _ => tab.set_atom_filter(&AtomFilter::Off),
                }
            }
            match (self.tabs.get_mut(active), &mut self.env) {
                (Some(tab), Some(env)) => {
                    tab.set_tool(self.tool.current());
                    let edit = EditInput {
                        visibility: &self.visibility,
                        multi_z: self.multi_z,
                        prefab: self.inspector.selected_prefab.as_ref(),
                        clipboard: self.clipboard.as_ref(),
                    };
                    let output = tab.show(ui, env, &edit);
                    self.take_output(&ctx, output);
                }
                _ if has_env => {
                    ui.centered_and_justified(|ui| {
                        ui.label("Open a map: File > Open... (Ctrl+O) or Open Available Map (Ctrl+Shift+O).");
                    });
                }
                _ => {}
            }
        });

        self.available_maps_window(&ctx);
        self.size_window(&ctx);
        self.replace_base_window(&ctx);
        self.unsaved_dialog(&ctx);
        self.errors_window(&ctx);
        self.about_window(&ctx);
        self.update_title(&ctx);
        self.run_bench(&ctx, dt);
    }
}
