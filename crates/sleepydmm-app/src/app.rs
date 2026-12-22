//! The editor window: menus, panels, panes of map tabs, and loading on background threads.
//!
//! As in StrongDMM, an environment (`.dme`) is opened first and maps are opened in it; opening
//! another environment closes the maps. Closing a modified map (or the environment, or the app)
//! asks whether to save it first.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use eframe::egui::containers::menu::{MenuButton, MenuConfig};
use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, PopupCloseBehavior};
use sleepydmm_core::Document;
use sleepydmm_core::clipboard::Clipboard;
use sleepydmm_core::closed_tabs::ClosedTabs;
use sleepydmm_core::env::Environment;
use sleepydmm_core::layout::{Axis, PaneLayout, Splits};
use sleepydmm_core::list_selection::{ListClick, ListSelection};
use sleepydmm_core::map::{Coord3, MapError, format_prefab};
use sleepydmm_core::map_size::{new_map, resize};
use sleepydmm_core::orient::Orientation;
use sleepydmm_core::scratchpad::{self, Autosave, Due};
use sleepydmm_core::screenshot::Levels;
use sleepydmm_core::search::{AtomQuery, Query};
use sleepydmm_core::shapes::Ellipse;
use sleepydmm_core::tools::{Tool, ToolChoice};
use sleepydmm_core::var_edit::sanitize_document;
use sleepydmm_core::view::{AtomFilter, Visibility};
use sleepydmm_core::workspace::{DocId, ViewId, Workspace};

use crate::connect::{self, Connect};
use crate::decals::{self, DecalWindow};
use crate::env_state::{EnvState, file_name};
use crate::filters::{self, Preset};
use crate::inspector::Inspector;
use crate::loading_screen::LoadingScreen;
use crate::map_tab::{
    EditInput, MapTab, MapView, ORIENT_HELP, ORIENTATIONS, ShotOptions, TabOutput, TileAction,
    doc_title, edit_error, is_same_file,
};
use crate::mapmanip::{self, MapmanipWindow};
use crate::panel_text::PanelText;
use crate::replace_base::ReplaceBaseDialog;
use crate::search_panel::SearchPanel;
use crate::settings::{MENU_MAPS, RECENT_ENVS, RECENT_MAPS, Settings, push_recent};
use crate::shell::{open_in_vscode, show_in_explorer};
use crate::tile_inspector::TileInspector;
use crate::tree::{ABSTRACT_HINT, EnvTree, TreeAction};
use crate::unknown_types::UnknownTypesWindow;
use crate::update::{self, UpdateCheck};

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
const TOOL_KEYS: [(Tool, Key, &str); 9] = [
    (Tool::Add, Key::Num1, "1"),
    (Tool::Fill, Key::Num2, "2"),
    (Tool::Select, Key::Num3, "3"),
    (Tool::Move, Key::Num4, "4"),
    (Tool::Pick, Key::Num5, "5"),
    (Tool::Delete, Key::Num6, "6"),
    (Tool::Replace, Key::Num7, "7"),
    (Tool::FloodFill, Key::Num8, "8"),
    (Tool::Circle, Key::Num9, "9"),
];

/// Keys that switch to a tool while held down, as in StrongDMM: S to Pick, D to Delete.
const HOLD_KEYS: [(Key, Tool); 2] = [(Key::S, Tool::Pick), (Key::D, Tool::Delete)];

/// The tabs of the top right panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopRight {
    Prefabs,
    Search,
    Tile,
}

/// The Open Available Map window.
#[derive(Default)]
struct AvailableMaps {
    filter: String,
    selected: ListSelection<PathBuf>,
}

/// A map loading, and the panes to show it in.
struct MapLoading {
    loading: Loading<Document>,
    panes: Vec<usize>,
}

/// What was chosen in the menu beside a pane's tabs.
#[derive(Debug, Clone)]
enum PaneAction {
    Available,
    Open,
    New,
    Scratchpad,
    Layout(PaneLayout),
    Close,
    /// A map open in another pane.
    Show(DocId),
    /// A recently used map.
    Recent(PathBuf),
    Resize(DocId, Coord3),
    Screenshot(ShotTarget),
}

/// Where a screenshot goes.
#[derive(Debug, Clone, Copy)]
enum ShotTarget {
    File,
    Clipboard,
}

/// The map size being typed into a pane's menu.
struct MenuSize {
    pane: usize,
    map: DocId,
    /// The map's size when typing started; if it is resized otherwise, typing starts over.
    from: Coord3,
    size: [i32; 3],
}

const SCRATCHPAD_HINT: &str =
    "This codebase's scratchpad, for common prefabs and trial edits. It saves itself.";

/// What to report when the scratchpad can't be opened.
fn scratchpad_error(error: MapError) -> String {
    format!("Opening the scratchpad failed, and its file was left as it is: {error}")
}

/// True if the paths name one file, however either is written.
fn same_path(a: &Path, b: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    canonical(a) == canonical(b)
}

/// The smallest a pane gets when there are several, in points.
const MIN_PANE: egui::Vec2 = egui::vec2(200.0, 150.0);
/// The space between panes, where their border is dragged.
const PANE_GAP: f32 = 8.0;

/// The map size window: for a new map, or for resizing this one.
struct SizeDialog {
    resize: Option<DocId>,
    size: [i32; 3],
}

/// Something that closes maps, waiting for the unsaved-changes dialog.
#[derive(Debug, Clone, PartialEq)]
enum CloseAction {
    /// A tab.
    Tab(ViewId),
    All,
    Env,
    /// Load another environment, which closes the maps.
    LoadEnv(PathBuf),
    Exit,
}

/// A close waiting for the user to save or drop the modified maps it would close.
struct PendingClose {
    action: CloseAction,
    /// The modified maps.
    maps: Vec<DocId>,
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
    /// What the window shows meanwhile.
    loading_screen: LoadingScreen,
    update: UpdateCheck,
    /// Tabs closed lately, for Ctrl+Shift+T.
    closed: ClosedTabs,
    map_loading: Vec<MapLoading>,
    /// Maps asked for while the environment was loading, with their panes.
    queued_maps: Vec<(PathBuf, usize)>,
    /// The open maps, in panes of tabs.
    workspace: Workspace<MapView>,
    /// Where the borders between panes are.
    splits: Splits,
    /// The layout Ctrl+\ goes to from a single pane: the last one with several.
    several: PaneLayout,
    /// The user's app data folder, if there is one.
    data_dir: Option<PathBuf>,
    /// The environment's scratchpad file. An open map with this path is the scratchpad: it saves
    /// itself and is never sanitized.
    scratchpad: Option<PathBuf>,
    autosave: Autosave,
    visibility: Visibility,
    multi_z: bool,
    /// Add picks the dir by the mouse's place in the tile.
    aim_dir: bool,
    /// What the Circle tool places.
    ellipse: Ellipse,
    tree: EnvTree,
    inspector: Inspector,
    tile_inspector: TileInspector,
    search: SearchPanel,
    top_right: TopRight,
    selected_type: Option<String>,
    /// Copied tiles, shared by all maps.
    clipboard: Option<Clipboard>,
    /// The text form of `clipboard`, to tell whether the system clipboard holds other tiles.
    clipboard_text: String,
    tool: ToolChoice,
    pending_close: Option<PendingClose>,
    /// The user chose to exit without saving: don't ask again.
    exit_confirmed: bool,
    errors: Vec<String>,
    /// The "Open Available Map" window, when open.
    available: Option<AvailableMaps>,
    /// The New Map or Resize window, when open.
    size_dialog: Option<SizeDialog>,
    /// The Autopipe and Autowire windows.
    connect: connect::Windows,
    decals: DecalWindow,
    mapmanip: MapmanipWindow,
    /// A map being opened, and the region (corners) to show in it once it is shown.
    reveal: Option<(PathBuf, Coord3, Coord3)>,
    replace_base: Option<ReplaceBaseDialog>,
    /// The Unknown Types windows, one per map.
    unknown_types: Vec<UnknownTypesWindow>,
    /// The map size in the open pane menu.
    menu_size: Option<MenuSize>,
    screenshot: ShotOptions,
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
            loading_screen: LoadingScreen::default(),
            update: UpdateCheck::default(),
            closed: ClosedTabs::default(),
            map_loading: Vec::new(),
            queued_maps: Vec::new(),
            workspace: Workspace::new(),
            splits: Splits {
                x: settings.pane_split.0,
                y: settings.pane_split.1,
            },
            several: PaneLayout::SideBySide,
            data_dir: eframe::storage_dir(crate::APP_NAME),
            scratchpad: None,
            autosave: Autosave::default(),
            visibility: start_visibility(),
            multi_z: settings.multi_z,
            aim_dir: settings.aim_dir,
            ellipse: Ellipse {
                width: settings.ellipse[0],
                height: settings.ellipse[1],
                band: settings.ellipse[2],
            },
            tree: EnvTree::default(),
            inspector: Inspector::default(),
            tile_inspector: TileInspector::default(),
            search: SearchPanel::default(),
            top_right: TopRight::Prefabs,
            selected_type: None,
            clipboard: None,
            clipboard_text: String::new(),
            tool: ToolChoice::new(Tool::Add),
            pending_close: None,
            exit_confirmed: false,
            errors: Vec::new(),
            available: None,
            size_dialog: None,
            connect: connect::Windows::default(),
            decals: DecalWindow::default(),
            mapmanip: MapmanipWindow::default(),
            reveal: None,
            replace_base: None,
            unknown_types: Vec::new(),
            menu_size: None,
            screenshot: ShotOptions {
                selection: settings.screenshot_selection,
                half: settings.screenshot_half,
                levels: Levels::from_id(&settings.screenshot_levels).unwrap_or_default(),
            },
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
        app.tree.dim_unmatched = app.settings.tree_dim_unmatched;
        app.search.by_area = app.settings.search_by_area;
        app.search.by_type = app.settings.search_by_type;
        app.inspector.set_vars_view(app.settings.vars.clone());
        app.tree_text.scale = app.settings.tree_text;
        app.filters_text.scale = app.settings.filters_text;
        app.prefabs_text.scale = app.settings.prefabs_text;
        app.vars_text.scale = app.settings.vars_text;
        // No maps are open yet, so there is nothing to move.
        app.set_layout(app.settings.saved_layout());

        let mut maps: Vec<(PathBuf, usize)> = maps.into_iter().map(|map| (map, 0)).collect();
        match dme {
            Some(dme) => app.load_env(ctx, &dme),
            None if app.settings.reopen => {
                if let Some(last) = app.settings.recent_envs.first().cloned()
                    && last.is_file()
                {
                    app.load_env(ctx, &last);
                    let panes = std::iter::once(&app.settings.open_maps)
                        .chain(&app.settings.more_panes)
                        .enumerate();
                    let open = panes.flat_map(|(pane, maps)| {
                        let files = maps.iter().filter(|map| map.is_file());
                        files.map(move |map| (map.clone(), pane))
                    });
                    maps.splice(0..0, open);
                }
            }
            None => {}
        }
        for (map, pane) in maps {
            app.open_map_in(ctx, &map, pane);
        }
        app
    }

    /// Copies what is kept elsewhere into the settings, to save them.
    fn sync_settings(&mut self) {
        let settings = &mut self.settings;
        let mut panes = self.workspace.panes().iter().map(|pane| {
            let docs = pane.views().iter().map(|view| view.doc);
            docs.filter_map(|id| self.workspace.doc(id)?.path().map(Path::to_owned))
                .collect::<Vec<PathBuf>>()
        });
        settings.open_maps = panes.next().unwrap_or_default();
        settings.more_panes = panes.collect();
        settings.pane_layout = self.workspace.layout().id().to_owned();
        settings.pane_split = (self.splits.x, self.splits.y);
        settings.sanitize = self.sanitize;
        settings.multi_z = self.multi_z;
        settings.aim_dir = self.aim_dir;
        settings.ellipse = [self.ellipse.width, self.ellipse.height, self.ellipse.band];
        settings.screenshot_selection = self.screenshot.selection;
        settings.screenshot_half = self.screenshot.half;
        settings.screenshot_levels = self.screenshot.levels.id().to_owned();
        settings.tree_checkboxes = self.tree.visibility_mode;
        settings.tree_dim_unmatched = self.tree.dim_unmatched;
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
        self.loading_screen = LoadingScreen::default();
        self.env_loading = Some(Loading::spawn(ctx, dme, |dme| {
            Environment::load(dme).map_err(|e| e.to_string())
        }));
    }

    fn close_env(&mut self) {
        self.env = None;
        self.env_loading = None;
        self.queued_maps.clear();
        self.close_all();
        // They are maps of this environment.
        self.closed = ClosedTabs::default();
        self.scratchpad = None;
        self.autosave = Autosave::default();
        // View settings outlive the environment: they are saved between runs too.
        let checkboxes = self.tree.visibility_mode;
        let dim_unmatched = self.tree.dim_unmatched;
        let (by_area, by_type) = (self.search.by_area, self.search.by_type);
        self.tree = EnvTree::default();
        self.tree.visibility_mode = checkboxes;
        self.tree.dim_unmatched = dim_unmatched;
        self.inspector.reset();
        self.tile_inspector.reset();
        self.search = SearchPanel::default();
        self.search.by_area = by_area;
        self.search.by_type = by_type;
        self.selected_type = None;
        self.available = None;
        self.size_dialog = None;
        self.connect = connect::Windows::default();
        self.decals = DecalWindow::default();
        // Its map was closed with the rest.
        self.mapmanip = MapmanipWindow::default();
        self.reveal = None;
        self.replace_base = None;
        self.unknown_types.clear();
        self.menu_size = None;
    }

    /// Opens a map in the focused pane.
    fn open_map(&mut self, ctx: &egui::Context, path: &Path) {
        self.open_map_in(ctx, path, self.workspace.focused());
    }

    fn open_map_in(&mut self, ctx: &egui::Context, path: &Path, pane: usize) {
        // However it was asked for, the scratchpad goes by the one spelling of its path.
        let scratch = self.scratchpad.clone().filter(|own| same_path(own, path));
        let path = scratch.as_deref().unwrap_or(path);
        let open = self
            .workspace
            .docs()
            .find(|(_, doc)| is_same_file(doc, path))
            .map(|(id, _)| id);
        if let Some(id) = open {
            self.show_map(pane, id);
            return;
        }
        if let Some(map) = self.map_loading.iter_mut().find(|m| m.loading.path == path) {
            if !map.panes.contains(&pane) {
                map.panes.push(pane);
            }
            return;
        }
        let Some(env) = &self.env else {
            if self.env_loading.is_some() {
                self.queued_maps.push((path.to_owned(), pane));
            } else {
                self.errors
                    .push("Open an environment (.dme) before opening a map.".to_owned());
            }
            return;
        };
        let defaults = scratch.is_some().then(|| env.defaults.clone());
        let loading = Loading::spawn(ctx, path, move |path| match defaults {
            Some(defaults) => scratchpad::open(path, &defaults).map_err(scratchpad_error),
            None => Document::open(path).map_err(|e| e.to_string()),
        });
        self.map_loading.push(MapLoading {
            loading,
            panes: vec![pane],
        });
    }

    /// Ends the stroke in the focused view, before the focus or its tab goes elsewhere.
    fn end_focused_stroke(&mut self) {
        if let Some(tab) = self.workspace.focused_mut() {
            tab.state.tools.end_stroke(tab.doc);
        }
    }

    /// Ends the strokes in every view of a map, before it is changed or saved as a whole.
    fn end_strokes(&mut self, map: DocId) {
        for view in self.workspace.views_of(map) {
            if let Some(tab) = self.workspace.tab_mut(view) {
                tab.state.tools.end_stroke(tab.doc);
            }
        }
    }

    fn focus_pane(&mut self, pane: usize) {
        if pane != self.workspace.focused() {
            self.end_focused_stroke();
            self.workspace.focus(pane);
        }
    }

    /// Shows an open map in `pane`. A new view of it starts where another one is looking.
    fn show_map(&mut self, pane: usize, map: DocId) {
        self.end_focused_stroke();
        self.workspace.show(pane, map, |doc, from| match from {
            Some(from) => MapView::beside(doc, from),
            None => MapView::new(doc),
        });
    }

    /// Rearranges the panes. Going from one pane to several, the scratchpad goes in the first of
    /// the new ones, unless it is all there is to see.
    fn set_layout(&mut self, layout: PaneLayout) {
        let old = self.workspace.layout();
        if layout == old {
            return;
        }
        self.end_focused_stroke();
        let moves = self.workspace.set_layout(layout);
        self.panes_moved(&moves);
        if old == PaneLayout::Single && !self.workspace.is_empty() {
            self.scratchpad_to_new_pane();
        }
    }

    /// Closes a pane other than the main one, leaving a layout with one fewer.
    fn close_pane(&mut self, pane: usize) {
        self.end_focused_stroke();
        if let Some(moves) = self.workspace.close_pane(pane) {
            self.panes_moved(&moves);
        }
    }

    /// Follows a change of layout, in which each old pane went to `moves[pane]`.
    fn panes_moved(&mut self, moves: &[usize]) {
        // Maps on their way go where their panes went.
        let moved = |pane: &mut usize| *pane = moves[(*pane).min(moves.len() - 1)];
        for map in &mut self.map_loading {
            map.panes.iter_mut().for_each(moved);
            map.panes.sort_unstable();
            map.panes.dedup();
        }
        for (_, pane) in &mut self.queued_maps {
            moved(pane);
        }
        let layout = self.workspace.layout();
        if layout != PaneLayout::Single {
            self.several = layout;
        }
    }

    /// Between a single pane and the last layout with several.
    fn toggle_layout(&mut self) {
        let single = self.workspace.layout() == PaneLayout::Single;
        self.set_layout(if single {
            self.several
        } else {
            PaneLayout::Single
        });
    }

    /// Opens the scratchpad in the first empty pane, or moves its tab there, if that leaves the
    /// pane it is in with something to show. The focus stays.
    fn scratchpad_to_new_pane(&mut self) {
        let mut panes = self.workspace.panes().iter();
        let Some(empty) = panes.position(|pane| pane.views().is_empty()) else {
            return;
        };
        let focused = self.workspace.focused();
        let Some(map) = self.scratchpad_map() else {
            self.open_scratchpad_in(empty);
            self.focus_pane(focused);
            return;
        };
        let tab = self.workspace.panes().iter().find_map(|pane| {
            let tab = pane.views().iter().find(|view| view.doc == map)?;
            (pane.views().len() > 1).then_some(tab.id)
        });
        if let Some(tab) = tab {
            self.end_focused_stroke();
            self.workspace.move_view(tab, empty);
        }
    }

    /// The scratchpad, if it is open.
    fn scratchpad_map(&self) -> Option<DocId> {
        let mut docs = self.workspace.docs();
        let found = docs.find(|(_, doc)| self.is_scratchpad(doc));
        found.map(|(id, _)| id)
    }

    fn is_scratchpad(&self, doc: &Document) -> bool {
        doc.path().is_some() && doc.path() == self.scratchpad.as_deref()
    }

    /// Shows the scratchpad in `pane`, opening it (or making it) first if need be. False if that
    /// failed, which is reported.
    fn open_scratchpad_in(&mut self, pane: usize) -> bool {
        let Some(env) = &self.env else {
            self.errors
                .push("Open an environment (.dme) before its scratchpad.".to_owned());
            return false;
        };
        let Some(path) = self.scratchpad.clone() else {
            self.errors
                .push("There is no app data folder to keep a scratchpad in.".to_owned());
            return false;
        };
        if let Some(map) = self.scratchpad_map() {
            self.show_map(pane, map);
        } else if let Some(map) = self.map_loading.iter_mut().find(|m| m.loading.path == path) {
            if !map.panes.contains(&pane) {
                map.panes.push(pane);
            }
        } else {
            // Small, so opened here and now: the pane it goes in is there at once.
            match scratchpad::open(&path, &env.defaults) {
                Ok(doc) => {
                    self.end_focused_stroke();
                    self.workspace.open(pane, doc, MapView::new);
                }
                Err(error) => {
                    self.errors.push(scratchpad_error(error));
                    return false;
                }
            }
        }
        true
    }

    /// Writes the open scratchpad to its file. A failure is reported.
    fn write_scratchpad(&mut self, map: DocId) -> bool {
        let Some(&view) = self.workspace.views_of(map).first() else {
            return false;
        };
        let Some(tab) = self.workspace.tab_mut(view) else {
            return false;
        };
        match tab.doc.save_replacing() {
            Ok(()) => true,
            Err(error) => {
                self.autosave.failed(tab.doc);
                self.errors.push(format!("Saving the scratchpad: {error}"));
                false
            }
        }
    }

    /// Saves the scratchpad's changes now, ending any stroke on it: before maps are closed.
    fn flush_scratchpad(&mut self) {
        let Some(map) = self.scratchpad_map() else {
            return;
        };
        let unsaved = |doc: &Document| doc.is_modified() || doc.is_editing();
        if self.workspace.doc(map).is_some_and(unsaved) {
            self.end_strokes(map);
            self.write_scratchpad(map);
        }
    }

    /// Lets the scratchpad save itself once it has been left alone a moment.
    fn autosave_scratchpad(&mut self, ctx: &egui::Context) {
        let Some(map) = self.scratchpad_map() else {
            self.autosave = Autosave::default();
            return;
        };
        let Some(doc) = self.workspace.doc(map) else {
            return;
        };
        match self.autosave.poll(doc, Instant::now()) {
            Due::Nothing => {}
            Due::Later(wait) => ctx.request_repaint_after(wait),
            Due::Now => {
                self.write_scratchpad(map);
                ctx.request_repaint();
            }
        }
    }

    /// What a map is called in tabs and titles.
    fn map_title(&self, doc: &Document) -> String {
        if self.is_scratchpad(doc) {
            "Scratchpad".to_owned()
        } else {
            doc_title(doc)
        }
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
        // The scratchpad saves itself, so it is only asked about if that fails.
        self.flush_scratchpad();
        // Closing a tab closes its map only if no other tab shows it.
        let maps: Vec<DocId> = self
            .workspace
            .docs()
            .filter(|(id, _)| match &action {
                CloseAction::Tab(view) => self.workspace.views_of(*id) == [*view],
                _ => true,
            })
            .filter(|(_, doc)| doc.is_modified())
            .map(|(id, _)| id)
            .collect();
        if maps.is_empty() {
            self.close_now(ctx, action);
        } else {
            self.pending_close = Some(PendingClose { action, maps });
        }
    }

    fn close_now(&mut self, ctx: &egui::Context, action: CloseAction) {
        match action {
            CloseAction::Tab(view) => {
                self.remember_closed(Some(view));
                if let Some(tab) = self.workspace.tab_mut(view) {
                    tab.state.tools.end_stroke(tab.doc);
                }
                self.workspace.close(view);
            }
            CloseAction::All => {
                self.remember_closed(None);
                self.close_all();
            }
            CloseAction::Env => self.close_env(),
            CloseAction::LoadEnv(path) => self.load_env(ctx, &path),
            CloseAction::Exit => {
                self.exit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    /// Notes the tab about to close, or with `None` all of them, to reopen later.
    fn remember_closed(&mut self, only: Option<ViewId>) {
        for (index, pane) in self.workspace.panes().iter().enumerate() {
            // The shown tab last, so it is the first to come back.
            let shown = pane.shown().map(|view| view.id);
            let mut views: Vec<_> = pane.views().iter().collect();
            views.sort_by_key(|view| Some(view.id) == shown);
            for view in views {
                if only.is_some_and(|only| only != view.id) {
                    continue;
                }
                if let Some(path) = self.workspace.doc(view.doc).and_then(Document::path) {
                    self.closed.push(path, index);
                }
            }
        }
    }

    /// Opens the map of the last tab closed again, in the pane it was in.
    fn reopen_closed(&mut self, ctx: &egui::Context) {
        let workspace = &self.workspace;
        let last = workspace.panes().len() - 1;
        let tab = self.closed.pop(|tab| {
            let views = workspace.panes()[tab.pane.min(last)].views();
            views.iter().any(|view| {
                let doc = workspace.doc(view.doc);
                doc.is_some_and(|doc| is_same_file(doc, &tab.path))
            })
        });
        if let Some(tab) = tab {
            self.open_map_in(ctx, &tab.path, tab.pane.min(last));
        }
    }

    /// The "save changes?" dialog for a pending close.
    fn unsaved_dialog(&mut self, ctx: &egui::Context) {
        let Some(pending) = &self.pending_close else {
            return;
        };
        let names: Vec<String> = self
            .workspace
            .docs()
            .filter(|(id, _)| pending.maps.contains(id))
            .map(|(_, doc)| self.map_title(doc).trim_end_matches('*').to_owned())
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
            for &map in &pending.maps {
                if !self.save_map(map, false) {
                    // Cancelled or failed: close nothing.
                    return;
                }
            }
        }
        self.close_now(ctx, pending.action);
    }

    /// Saves a map to its file, asking for one if it has none or `ask` is set. Returns false if
    /// the user cancelled or saving failed.
    fn save_map(&mut self, map: DocId, ask: bool) -> bool {
        let scratch = Some(map) == self.scratchpad_map();
        if scratch {
            // It is never sanitized: it may hold things this branch of the codebase doesn't know.
            self.end_strokes(map);
            let written = self.write_scratchpad(map);
            if !ask {
                return written;
            }
        }
        let Some(doc) = self.workspace.doc(map) else {
            return false;
        };
        // Saving the scratchpad elsewhere starts from no particular file.
        let path = match doc.path().filter(|_| !(scratch && ask)) {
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
        self.end_strokes(map);
        let Some(&view) = self.workspace.views_of(map).first() else {
            return false;
        };
        let Some(tab) = self.workspace.tab_mut(view) else {
            return false;
        };
        if self.sanitize
            && let Some(env) = &self.env
            && let Some(error) = edit_error(sanitize_document(tab.doc, &env.env))
        {
            self.errors.push(error);
            return false;
        }
        match tab.doc.save_as(&path) {
            Ok(()) => {
                push_recent(&mut self.settings.recent_maps, &path, RECENT_MAPS);
                true
            }
            Err(error) => {
                self.errors
                    .push(format!("Saving {}: {error}", path.display()));
                false
            }
        }
    }

    /// Saves the focused pane's map.
    fn save_current(&mut self, ask: bool) {
        if let Some((view, _)) = self.workspace.current() {
            self.save_map(view.doc, ask);
        }
    }

    fn save_all(&mut self) {
        let modified: Vec<DocId> = self
            .workspace
            .docs()
            .filter(|(_, doc)| doc.is_modified())
            .map(|(id, _)| id)
            .collect();
        for map in modified {
            if !self.save_map(map, false) {
                return;
            }
        }
    }

    fn close_all(&mut self) {
        // It may have changed since the close was asked for.
        self.flush_scratchpad();
        self.workspace.close_all();
        self.map_loading.clear();
    }

    /// Takes in what the loading threads finished.
    fn poll_loading(&mut self, ctx: &egui::Context) {
        if let Some(loading) = &self.env_loading
            && (self.bench.is_some() || self.loading_screen.done())
            && let Some(result) = loading.poll()
        {
            let loading = self.env_loading.take().expect("checked above");
            match result {
                Ok(env) => {
                    println!(
                        "loaded {} in {:.2?} ({} types, {} diagnostics)",
                        loading.path.display(),
                        env.load_time,
                        env.types().count(),
                        env.diagnostics
                    );
                    push_recent(&mut self.settings.recent_envs, &loading.path, RECENT_ENVS);
                    let queued = std::mem::take(&mut self.queued_maps);
                    self.close_env();
                    let env = EnvState::new(env, self.settings.smooth_walls);
                    let codebase = env.config.as_ref().map(|config| config.name.as_str());
                    self.scratchpad = self
                        .data_dir
                        .as_deref()
                        .map(|data| scratchpad::path(data, env.env.dme(), codebase));
                    self.env = Some(env);
                    for (path, pane) in queued {
                        self.open_map_in(ctx, &path, pane);
                    }
                }
                Err(error) => self.errors.push(error),
            }
        }
        // In the order they were asked for, so several opened at once get their tabs in order.
        while let Some(result) = self.map_loading.first().and_then(|map| map.loading.poll()) {
            let MapLoading { loading, panes } = self.map_loading.remove(0);
            match result {
                Ok(doc) => {
                    println!(
                        "loaded {} ({}) in {:.2?}",
                        loading.path.display(),
                        doc.map().size(),
                        loading.started.elapsed()
                    );
                    if self.scratchpad.as_ref() != Some(&loading.path) {
                        push_recent(&mut self.settings.recent_maps, &loading.path, RECENT_MAPS);
                    }
                    self.end_focused_stroke();
                    let first = panes.first().copied().unwrap_or(0);
                    let map = self.workspace.open(first, doc, MapView::new);
                    for &pane in panes.iter().skip(1) {
                        self.show_map(pane, map);
                    }
                    self.open_unknown_types(map, false);
                }
                Err(error) => self.errors.push(error),
            }
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Checked before anything can take the keyboard, so a release is never missed.
        if let Some(held) = self.tool.held() {
            let down = |&(key, tool): &(Key, Tool)| tool == held && ctx.input(|i| i.key_down(key));
            if !HOLD_KEYS.iter().any(down) {
                self.tool.release();
            }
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
            self.available = Some(AvailableMaps::default());
        }
        if pressed(Modifiers::COMMAND, Key::O) {
            self.open_dialog(ctx);
        }
        if pressed(ctrl_shift, Key::W) {
            self.request_close(ctx, CloseAction::All);
        }
        if pressed(Modifiers::COMMAND, Key::W)
            && let Some((view, _)) = self.workspace.current()
        {
            self.request_close(ctx, CloseAction::Tab(view.id));
        }
        if pressed(ctrl_shift, Key::T) {
            self.reopen_closed(ctx);
        }
        if pressed(Modifiers::COMMAND, Key::Backslash) {
            self.toggle_layout();
        }
        if pressed(ctrl_shift, Key::S) {
            self.save_all();
        }
        if pressed(Modifiers::COMMAND, Key::S) {
            self.save_current(false);
        }
        if (pressed(ctrl_shift, Key::Z) || pressed(Modifiers::COMMAND, Key::Y))
            && let Some(tab) = self.workspace.focused_mut()
        {
            MapTab::from(tab).redo();
        }
        if pressed(Modifiers::COMMAND, Key::Z)
            && let Some(tab) = self.workspace.focused_mut()
        {
            MapTab::from(tab).undo();
        }
        for (tool, key, _) in TOOL_KEYS {
            if pressed(Modifiers::NONE, key) {
                self.tool.choose(tool);
            }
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
        // Shift+R first: R also matches it.
        let anticlockwise = pressed(Modifiers::SHIFT, Key::R);
        let actions = [
            (copy, TileAction::Copy),
            (cut, TileAction::Cut),
            (paste, TileAction::Paste),
            (pressed(Modifiers::NONE, Key::Delete), TileAction::Delete),
            (pressed(Modifiers::COMMAND, Key::D), TileAction::Deselect),
            (
                anticlockwise,
                TileAction::Orient(Orientation::ANTICLOCKWISE),
            ),
            (
                pressed(Modifiers::NONE, Key::R),
                TileAction::Orient(Orientation::CLOCKWISE),
            ),
            (
                pressed(Modifiers::NONE, Key::H),
                TileAction::Orient(Orientation::FLIP_HORIZONTAL),
            ),
            (
                pressed(Modifiers::NONE, Key::V),
                TileAction::Orient(Orientation::FLIP_VERTICAL),
            ),
        ];
        // These act at the mouse, so on the pane under it, which takes the focus.
        let under_mouse = self.workspace.panes().iter().position(|pane| {
            pane.shown()
                .is_some_and(|view| view.state.hovered.is_some())
        });
        for (on, action) in actions {
            if on {
                if let Some(pane) = under_mouse {
                    self.focus_pane(pane);
                }
                self.tile_action(ctx, action, None);
            }
        }
        // After the shortcuts with Ctrl and these keys (Ctrl+S, Ctrl+D), which would also match.
        for (key, tool) in HOLD_KEYS {
            if pressed(Modifiers::NONE, key) {
                self.tool.hold(tool);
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
                && let Some(tab) = self.workspace.focused_mut()
                && let Some(env) = &self.env
            {
                self.search.step(&mut tab.into(), &env.env, step);
            }
        }
    }

    /// Rotates or flips the focused map as a whole.
    fn orient_map(&mut self, orientation: Orientation) {
        let (Some(tab), Some(env)) = (self.workspace.focused_mut(), self.env.as_mut()) else {
            return;
        };
        if let Some(error) = MapTab::from(tab).orient_map(orientation, env) {
            self.errors.push(error);
        }
    }

    /// Takes over tiles on the system clipboard, copied from a chat or another SleepyDMM, say. If
    /// it holds anything else, the tiles copied last stay. False if there is nothing to paste.
    fn read_system_clipboard(&mut self) -> bool {
        let text = arboard::Clipboard::new().and_then(|mut system| system.get_text());
        if let Ok(text) = text
            && text != self.clipboard_text
        {
            match Clipboard::from_text(&text) {
                Ok(Some(tiles)) => {
                    self.clipboard = Some(tiles);
                    self.clipboard_text = text;
                }
                Ok(None) => {}
                Err(error) => {
                    self.errors.push(format!(
                        "The clipboard holds damaged tiles: {error}. They may be cut short, or \
                         changed by a chat's formatting: sending them as a file or in a code \
                         block (```) avoids that."
                    ));
                    return false;
                }
            }
        }
        if self.clipboard.is_none() {
            self.errors
                .push("There are no tiles to paste: copy some first.".to_owned());
        }
        self.clipboard.is_some()
    }

    /// Copy, cut, paste, delete, deselect or turn in the focused view, at `at` or else the tile
    /// last hovered.
    fn tile_action(&mut self, ctx: &egui::Context, action: TileAction, at: Option<Coord3>) {
        if action == TileAction::Paste
            && self.workspace.current().is_some()
            && !self.read_system_clipboard()
        {
            return;
        }
        let (Some(tab), Some(env)) = (self.workspace.focused_mut(), self.env.as_mut()) else {
            return;
        };
        let edit = EditInput {
            visibility: &self.visibility,
            multi_z: self.multi_z,
            lighting: self.settings.lighting,
            aim: self.aim_dir,
            ellipse: self.ellipse,
            prefab: env.env.placeable(self.inspector.selected_prefab.as_ref()),
            picked: self.inspector.picked_on(tab.doc_id),
            clipboard: self.clipboard.as_ref(),
            focused: true,
            routes: Vec::new(),
            decals: &[],
            manip: None,
        };
        let output = MapTab::from(tab).tile_action(action, at, &edit, env);
        self.take_output(ctx, output);
    }

    /// Acts on what a map tab did: picked atoms, copied tiles, tool changes, errors.
    fn take_output(&mut self, ctx: &egui::Context, output: TabOutput) {
        if let Some(coord) = output.inspect
            && let Some((view, _)) = self.workspace.current()
        {
            self.tile_inspector.inspect(view.doc, coord);
            self.top_right = TopRight::Tile;
        }
        if let Some(atom) = output.picked {
            if let Some(env) = &self.env {
                self.tree.reveal(env, &atom.prefab.path);
            }
            self.selected_type = Some(atom.prefab.path.clone());
            if let Some((view, _)) = self.workspace.current() {
                self.inspector.pick(view.doc, atom);
            }
        }
        if let Some(copied) = output.copied {
            self.clipboard_text = copied.to_text();
            ctx.copy_text(self.clipboard_text.clone());
            self.clipboard = Some(copied);
        }
        if let Some(at) = output.paste {
            self.tile_action(ctx, TileAction::Paste, Some(at));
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
        if let Some((file, line)) = output.definition
            && let Err(error) = open_in_vscode(&file, line)
        {
            self.errors.push(error);
        }
        if let Some(tool) = output.connect {
            self.connect.open(tool, true);
        }
        if output.autodecals {
            self.decals.open();
        }
        if let (Some(dir), Some(env)) = (output.turn, &self.env) {
            let error = self.inspector.turn(env, &mut self.workspace, dir);
            self.errors.extend(error);
        }
        if output.stop_manip {
            self.mapmanip.stop(&mut self.workspace);
        }
        if let Some(index) = output.manip_source {
            self.open_manip_source(ctx, index);
        }
        self.errors.extend(output.error);
    }

    /// Opens the submaps file the mapmanip preview's insertion `index` came from, in the focused
    /// pane, and shows the submap there.
    fn open_manip_source(&mut self, ctx: &egui::Context, index: usize) {
        let Some((path, a, b)) = self.mapmanip.source(index) else {
            return;
        };
        self.open_map(ctx, &path);
        self.reveal = Some((path, a, b));
    }

    /// Shows the region waiting to be shown, once its map is shown in the focused pane (and
    /// drawn, so the view knows its size). Given up if the map is neither open nor loading.
    fn reveal_pending(&mut self) {
        let Some((path, a, b)) = self.reveal.clone() else {
            return;
        };
        let loading = self.map_loading.iter().any(|m| m.loading.path == path);
        let open = self
            .workspace
            .docs()
            .any(|(_, doc)| is_same_file(doc, &path));
        if !loading && !open {
            self.reveal = None;
            return;
        }
        if let Some(tab) = self.workspace.focused_mut()
            && is_same_file(tab.doc, &path)
            && tab.state.view_rect.width() > 0.0
        {
            mapmanip::reveal(&mut MapTab::from(tab), a, b);
            self.reveal = None;
        }
    }

    fn connect_windows(&mut self, ctx: &egui::Context) {
        let Some(env) = &mut self.env else {
            return;
        };
        let tab = self.workspace.focused_mut().map(MapTab::from);
        let error = self.connect.show(ctx, tab, env, &self.visibility);
        self.errors.extend(error);
        let tab = self.workspace.focused_mut().map(MapTab::from);
        let error = self.decals.show(ctx, tab, env, &self.visibility);
        self.errors.extend(error);
        let focused = self.workspace.current().map(|(view, _)| view.doc);
        let action = self.mapmanip.show(ctx, &mut self.workspace, env, focused);
        match action {
            Some(mapmanip::Action::Show(a, b)) => {
                if let Some(view) = self.mapmanip_view()
                    && let Some(tab) = self.workspace.tab_mut(view)
                {
                    mapmanip::reveal(&mut MapTab::from(tab), a, b);
                }
            }
            Some(mapmanip::Action::Source(index)) => self.open_manip_source(ctx, index),
            None => {}
        }
    }

    /// The view of the previewed map to show things in: the focused one if it shows it, else
    /// the first.
    fn mapmanip_view(&self) -> Option<ViewId> {
        let doc = self.mapmanip.previewed()?;
        if let Some((view, _)) = self.workspace.current()
            && view.doc == doc
        {
            return Some(view.id);
        }
        self.workspace.views_of(doc).first().copied()
    }

    /// The Tools menu. Its windows start on the selection if there is one to run on.
    fn tools_menu(&mut self, ui: &mut egui::Ui) {
        let selection = self
            .workspace
            .focused_mut()
            .map(MapTab::from)
            .is_some_and(|tab| tab.can_act_on_selection(None));
        for tool in Connect::ALL {
            let configured = self.env.as_ref().is_some_and(|env| tool.is_configured(env));
            if ui
                .add_enabled(configured, egui::Button::new(format!("{}...", tool.name())))
                .on_hover_text(tool.help())
                .on_disabled_hover_text("Needs a codebase with a config for it")
                .clicked()
            {
                self.connect.open(tool, selection);
            }
        }
        let configured = self.env.as_ref().is_some_and(decals::is_configured);
        if ui
            .add_enabled(
                configured,
                egui::Button::new(format!("{}...", decals::NAME)),
            )
            .on_hover_text(decals::HELP)
            .on_disabled_hover_text("Needs a codebase with a config for it")
            .clicked()
        {
            self.decals.open();
        }
        ui.separator();
        if ui
            .add_enabled(
                self.env.is_some(),
                egui::Button::new(format!("{}...", mapmanip::NAME)),
            )
            .on_hover_text(mapmanip::HELP)
            .on_disabled_hover_text("Needs a codebase")
            .clicked()
        {
            self.mapmanip.open();
        }
    }

    fn open_replace_base(&mut self, path: String) {
        if self.workspace.current().is_none() {
            self.errors
                .push("Open a map to replace types on it".to_owned());
        } else {
            self.replace_base = Some(ReplaceBaseDialog::new(path));
        }
    }

    /// Opens the Unknown Types window of `map`, if it has any. `asked`: from the menu, so say so
    /// if it has none.
    fn open_unknown_types(&mut self, map: DocId, asked: bool) {
        let Some(env) = &self.env else {
            return;
        };
        if self.unknown_types.iter().any(|window| window.map() == map) {
            return;
        }
        match UnknownTypesWindow::open(&self.workspace, &env.env, map) {
            Some(window) => self.unknown_types.push(window),
            None if asked => self
                .errors
                .push("The map has no types the codebase doesn't have.".to_owned()),
            None => {}
        }
    }

    fn unknown_types_windows(&mut self, ctx: &egui::Context) {
        let Some(env) = &self.env else {
            return;
        };
        let selected = self.selected_type.as_deref();
        let mut errors = Vec::new();
        self.unknown_types.retain_mut(|window| {
            let (open, error) = window.show(ctx, &mut self.workspace, &env.env, selected);
            errors.extend(error);
            open
        });
        self.errors.extend(errors);
    }

    fn replace_base_window(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.replace_base else {
            return;
        };
        let (Some(tab), Some(env)) = (self.workspace.focused_mut(), &mut self.env) else {
            // The last map was closed.
            self.replace_base = None;
            return;
        };
        let (open, error) = dialog.show(ctx, &mut tab.into(), env);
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
                    self.new_map_dialog();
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
                    self.available = Some(AvailableMaps::default());
                }
                if ui
                    .add_enabled(self.env.is_some(), egui::Button::new("Open Scratchpad"))
                    .on_hover_text(SCRATCHPAD_HINT)
                    .clicked()
                {
                    self.open_scratchpad_in(self.workspace.focused());
                }
                let reopen = egui::Button::new("Reopen Closed Map").shortcut_text("Ctrl+Shift+T");
                if ui.add_enabled(!self.closed.is_empty(), reopen).clicked() {
                    self.reopen_closed(&ctx);
                }
                self.recent_menus(ui);
                ui.separator();
                let has_tab = self.workspace.current().is_some();
                if ui
                    .add_enabled(has_tab, egui::Button::new("Save").shortcut_text("Ctrl+S"))
                    .clicked()
                {
                    self.save_current(false);
                }
                if ui
                    .add_enabled(has_tab, egui::Button::new("Save As..."))
                    .clicked()
                {
                    self.save_current(true);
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
                    && let Some((view, _)) = self.workspace.current()
                {
                    self.request_close(&ctx, CloseAction::Tab(view.id));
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
                let (undo, redo) = match self.workspace.current() {
                    Some((_, doc)) => (
                        doc.undo_name().map(str::to_owned),
                        doc.redo_name().map(str::to_owned),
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
                let has_tab = self.workspace.current().is_some();
                if let Some(tab) = self.workspace.focused_mut() {
                    let mut tab = MapTab::from(tab);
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
                    ("Paste", "Ctrl+V", TileAction::Paste, has_tab),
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
                        self.tile_action(&ctx, action, None);
                    }
                }
                ui.separator();
                for (orientation, shortcut) in ORIENTATIONS {
                    let button = egui::Button::new(orientation.name()).shortcut_text(shortcut);
                    if ui
                        .add_enabled(has_tab, button)
                        .on_hover_text(ORIENT_HELP)
                        .clicked()
                    {
                        self.tile_action(&ctx, TileAction::Orient(orientation), None);
                    }
                }
            });
            ui.menu_button("Map", |ui| {
                let current = self.workspace.current();
                if ui
                    .add_enabled(current.is_some(), egui::Button::new("Resize..."))
                    .on_hover_text("Change the map's size")
                    .clicked()
                    && let Some((view, doc)) = current
                {
                    let size = doc.map().size();
                    self.size_dialog = Some(SizeDialog {
                        resize: Some(view.doc),
                        size: [size.x, size.y, size.z],
                    });
                }
                let has_tab = self.workspace.current().is_some();
                ui.add_enabled_ui(has_tab && self.env.is_some(), |ui| {
                    ui.menu_button("Rotate or Flip Map", |ui| {
                        let half = (Orientation::HALF_TURN, "");
                        for (orientation, _) in ORIENTATIONS.into_iter().chain([half]) {
                            if ui
                                .button(orientation.name())
                                .on_hover_text("The whole map, every atom (hidden ones too)")
                                .clicked()
                            {
                                self.orient_map(orientation);
                            }
                        }
                    });
                });
                if ui
                    .add_enabled(has_tab && self.env.is_some(), egui::Button::new("Unknown Types..."))
                    .on_hover_text("Remove or replace the types the map uses that the codebase doesn't have")
                    .clicked()
                    && let Some((view, _)) = self.workspace.current()
                {
                    self.open_unknown_types(view.doc, true);
                }
                ui.separator();
                let current = self.workspace.current();
                let file = current.and_then(|(_, doc)| doc.path());
                let mut result = Ok(());
                if ui
                    .add_enabled(file.is_some(), egui::Button::new("Show in Explorer"))
                    .on_disabled_hover_text("The map has no file yet")
                    .clicked()
                    && let Some(file) = file
                {
                    result = show_in_explorer(file);
                }
                if ui
                    .add_enabled(file.is_some(), egui::Button::new("Go to File (VS Code)"))
                    .on_disabled_hover_text("The map has no file yet")
                    .clicked()
                    && let Some(file) = file
                {
                    result = open_in_vscode(file, 1);
                }
                self.errors.extend(result.err());
            });
            ui.menu_button("Tools", |ui| self.tools_menu(ui));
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
                match self.workspace.focused_mut() {
                    Some(tab) => MapTab::from(tab).focus_buttons(ui, None),
                    None => {
                        ui.add_enabled(false, egui::Button::new("Focus on Selection"));
                        ui.add_enabled(false, egui::Button::new("Clear Focus"));
                    }
                }
                ui.separator();
                if let Some(layout) = layout_menu(ui, self.workspace.layout()) {
                    self.set_layout(layout);
                }
                if ui
                    .add(check_item("Multi-Z Rendering", self.multi_z).shortcut_text("Ctrl+0"))
                    .on_hover_text("Draw the z-levels below the current one, darkened")
                    .clicked()
                {
                    self.multi_z = !self.multi_z;
                }
                if ui
                    .add(check_item("Draw as in Game", self.settings.smooth_walls))
                    .on_hover_text("Draw walls, windows and tables joined to their neighbours, window spawners as the windows they make, airlocks in their paint colours, and lights on their walls, as in game")
                    .clicked()
                {
                    self.settings.smooth_walls = !self.settings.smooth_walls;
                    if let Some(env) = &mut self.env {
                        env.looks.set_smooth(self.settings.smooth_walls);
                    }
                }
                let has_lighting = self
                    .env
                    .as_ref()
                    .is_some_and(|env| env.config.as_ref().is_some_and(|c| c.lighting.is_some()));
                if ui
                    .add_enabled(has_lighting, check_item("Lighting", self.settings.lighting))
                    .on_hover_text("Draw the map as dark or lit as it would be in game, from its light fixtures and other lights, and starlight. The status bar shows the light of the tile under the mouse")
                    .on_disabled_hover_text("The codebase config doesn't say how lighting works")
                    .clicked()
                {
                    self.settings.lighting = !self.settings.lighting;
                }
                ui.separator();
                if ui
                    .add(check_item("Grey Out Unmatched Types", self.tree.dim_unmatched))
                    .on_hover_text("While filtering the types panel, grey out the types shown only because a subtype matches")
                    .clicked()
                {
                    self.tree.dim_unmatched = !self.tree.dim_unmatched;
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
                let daily = check_item("Check for Updates Daily", self.settings.check_updates);
                if ui
                    .add(daily)
                    .on_hover_text("Ask GitHub once a day whether there is a newer release")
                    .clicked()
                {
                    self.settings.check_updates = !self.settings.check_updates;
                }
                if ui.button("About").clicked() {
                    self.about = true;
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((view, _)) = self.workspace.current() {
                    ui.weak(format!("{:.1} ms", self.frame_ms))
                        .on_hover_text(format!("{} quads drawn", view.state.quads_drawn));
                }
                if let Some(env) = &self.env {
                    ui.label(env.name())
                        .on_hover_text(env.env.dme().display().to_string());
                }
                if let Some(tag) = update::available(&self.settings)
                    && ui
                        .link(format!("Update available: {tag}"))
                        .on_hover_text(update::LATEST_PAGE)
                        .clicked()
                {
                    let page = egui::OpenUrl::new_tab(update::LATEST_PAGE);
                    ui.ctx().open_url(page);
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
                .recent_maps_under(root)
                .take(MENU_MAPS)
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
        self.splits = Splits::default();
    }

    /// A pane's tabs, and the menu beside them.
    fn tab_bar(&mut self, ui: &mut egui::Ui, index: usize) {
        let focused = index == self.workspace.focused();
        let split = self.workspace.panes().len() > 1;
        let layout = self.workspace.layout();
        let closable = self.workspace.can_close_pane(index);
        let mut activate = None;
        let mut close = None;
        let mut chosen = None;
        let shown = self.workspace.panes()[index].shown().map(|view| view.id);
        let row = ui.horizontal(|ui| {
            // Room for the menu button after the tabs, however many there are.
            let button = ui.spacing().interact_size.x;
            let width = (ui.available_width() - button).max(0.0);
            egui::ScrollArea::horizontal()
                .id_salt("tabs")
                .max_width(width)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for view in self.workspace.panes()[index].views() {
                            let Some(doc) = self.workspace.doc(view.doc) else {
                                continue;
                            };
                            let is_shown = Some(view.id) == shown;
                            let mut text = egui::RichText::new(self.map_title(doc));
                            // With several panes, which one the keyboard goes to.
                            if split && is_shown {
                                text = if focused { text.strong() } else { text.weak() };
                            }
                            let mut label = ui.selectable_label(is_shown, text);
                            if let Some(path) = doc.path() {
                                let mut hint = path.display().to_string();
                                if self.is_scratchpad(doc) {
                                    hint = format!("{SCRATCHPAD_HINT}\n{hint}");
                                }
                                label = label.on_hover_text(hint);
                            }
                            if label.clicked() {
                                activate = Some(view.id);
                            }
                            if label.middle_clicked()
                                || ui
                                    .add(egui::Button::new("×").frame(false).small())
                                    .on_hover_text("Close (Ctrl+W)")
                                    .clicked()
                            {
                                close = Some(view.id);
                            }
                            ui.separator();
                        }
                        for map in &self.map_loading {
                            if map.panes.contains(&index) {
                                ui.spinner();
                                if self.scratchpad.as_ref() == Some(&map.loading.path) {
                                    ui.weak("Scratchpad");
                                } else {
                                    ui.weak(file_name(&map.loading.path));
                                }
                                ui.separator();
                            }
                        }
                    });
                });
            let mut hint = "Open a map in this pane, or change the layout".to_owned();
            if closable {
                hint += "\nMiddle-click here or right of here to close this view";
            }
            // Stays open while sizes are typed and boxes ticked; choosing something closes it.
            let config = MenuConfig::new().close_behavior(PopupCloseBehavior::CloseOnClickOutside);
            let (button, menu) = MenuButton::new("⏷").config(config).ui(ui, |ui| {
                let others = self.open_map_items(ui, index);
                chosen = others.or(self.open_items(ui));
                ui.separator();
                if self.workspace.panes()[index].shown().is_some() {
                    let of_map = self.map_items(ui, index);
                    chosen = of_map.or(chosen.take());
                    ui.separator();
                }
                if closable {
                    let item = egui::Button::new("Close View").shortcut_text("Middle Click");
                    if ui
                        .add(item)
                        .on_hover_text("Its tabs move to the view that takes its place")
                        .clicked()
                    {
                        chosen = Some(PaneAction::Close);
                    }
                }
                if let Some(layout) = layout_menu(ui, layout) {
                    chosen = Some(PaneAction::Layout(layout));
                }
                if chosen.is_some() {
                    ui.close();
                }
            });
            if menu.is_none() && self.menu_size.as_ref().is_some_and(|s| s.pane == index) {
                self.menu_size = None;
            }
            button.on_hover_text(hint)
        });
        // The menu button and the empty rest of the tab bar close the view on a middle click.
        if closable {
            let (button, mut rest) = (row.inner, row.response.rect);
            rest.min.x = button.rect.right();
            rest.max.x = ui.max_rect().right();
            let rest = ui.interact(rest, ui.scope_id().with("close_view"), egui::Sense::click());
            if button.middle_clicked() || rest.middle_clicked() {
                chosen = Some(PaneAction::Close);
            }
        }
        if let Some(view) = activate {
            self.end_focused_stroke();
            self.workspace.activate(view);
        }
        if let Some(action) = chosen {
            self.pane_action(ui.ctx(), index, action);
        }
        if let Some(view) = close {
            self.request_close(ui.ctx(), CloseAction::Tab(view));
        }
    }

    /// The maps open in other panes, to show in this one too, followed by a separator.
    fn open_map_items(&self, ui: &mut egui::Ui, index: usize) -> Option<PaneAction> {
        // The scratchpad has its own item.
        let others: Vec<(DocId, &Document)> = self
            .workspace
            .docs_not_in(index)
            .filter(|(_, doc)| !self.is_scratchpad(doc))
            .collect();
        if others.is_empty() {
            return None;
        }
        let mut chosen = None;
        ui.weak("Open maps");
        for (map, doc) in others {
            let mut item = ui.button(self.map_title(doc));
            if let Some(path) = doc.path() {
                item = item.on_hover_text(path.display().to_string());
            }
            if item.clicked() {
                chosen = Some(PaneAction::Show(map));
            }
        }
        ui.separator();
        chosen
    }

    /// The ways to open a map in a pane.
    fn open_items(&self, ui: &mut egui::Ui) -> Option<PaneAction> {
        let has_env = self.env.is_some();
        let mut chosen = None;
        let items = [
            (
                "Open Available Map...",
                "Ctrl+Shift+O",
                PaneAction::Available,
                has_env,
            ),
            ("Open...", "Ctrl+O", PaneAction::Open, true),
            ("New Map...", "", PaneAction::New, has_env),
            ("Open Scratchpad", "", PaneAction::Scratchpad, has_env),
        ];
        for (label, shortcut, action, enabled) in items {
            let item = egui::Button::new(label).shortcut_text(shortcut);
            if ui.add_enabled(enabled, item).clicked() {
                chosen = Some(action);
            }
        }
        chosen
    }

    /// The maps of this environment used lately that aren't open, after a separator.
    fn recent_items(&self, ui: &mut egui::Ui) -> Option<PaneAction> {
        let root = self.env.as_ref()?.env.root_dir();
        let closed = |path: &&PathBuf| {
            !self
                .workspace
                .docs()
                .any(|(_, doc)| is_same_file(doc, path))
        };
        let recent: Vec<&PathBuf> = self
            .settings
            .recent_maps_under(root)
            .filter(closed)
            .take(MENU_MAPS)
            .collect();
        if recent.is_empty() {
            return None;
        }
        let names: Vec<String> = recent
            .iter()
            .map(|path| {
                let name = path.strip_prefix(root).unwrap_or(path);
                name.display().to_string()
            })
            .collect();
        let width = list_width(ui, &names);
        let mut chosen = None;
        ui.separator();
        left_aligned(ui, width, |ui| {
            ui.weak("Recent maps");
            for (path, name) in recent.into_iter().zip(names) {
                if ui.button(name).clicked() {
                    chosen = Some(PaneAction::Recent(path.clone()));
                }
            }
        });
        chosen
    }

    /// The pane menu's part about the map shown: its size, and screenshots of it.
    fn map_items(&mut self, ui: &mut egui::Ui, index: usize) -> Option<PaneAction> {
        let selected = MapTab::from(self.workspace.shown_mut(index)?).selected();
        let map = self.workspace.panes()[index].shown()?.doc;
        let old = self.workspace.doc(map)?.map().size();
        let kept = self
            .menu_size
            .take()
            .filter(|s| s.pane == index && s.map == map && s.from == old);
        let state = self.menu_size.insert(kept.unwrap_or(MenuSize {
            pane: index,
            map,
            from: old,
            size: [old.x, old.y, old.z],
        }));
        let mut chosen = None;
        ui.weak("Map size");
        ui.horizontal(|ui| {
            for (label, value) in ["X", "Y", "Z"].into_iter().zip(&mut state.size) {
                ui.label(label);
                ui.add(egui::DragValue::new(value).range(1..=4096));
            }
            let [x, y, z] = state.size;
            let size = Coord3::new(x, y, z);
            if ui
                .add_enabled(size != old, egui::Button::new("Apply"))
                .on_hover_text(
                    "The map grows or shrinks at the top, the right and the last z-levels; new \
                     tiles get the turf and area of the bottom right corner",
                )
                .clicked()
            {
                chosen = Some(PaneAction::Resize(map, size));
            }
        });
        let [x, y, z] = state.size;
        if x < old.x || y < old.y || z < old.z {
            ui.colored_label(ui.visuals().warn_fg_color, "Tiles will be removed.");
        }
        ui.separator();
        ui.checkbox(&mut self.screenshot.selection, "Screenshot Selection Only")
            .on_hover_text("Only the selected tiles; otherwise whole z-levels");
        ui.checkbox(&mut self.screenshot.half, "Half Resolution Screenshot")
            .on_hover_text("16 pixels a tile instead of 32, for huge screenshots");
        for levels in Levels::ALL {
            let (label, hint) = match levels {
                Levels::Current => (
                    "Current Z-Level",
                    "With the levels below it if Multi-Z Rendering is on",
                ),
                Levels::Separate => (
                    "All Z-Levels, Separate",
                    "Each level up to the current one by itself, next to each other",
                ),
                Levels::Stacked => (
                    "All Z-Levels, Stacked",
                    "Each level up to the current one over those below it, next to each other",
                ),
            };
            ui.radio_value(&mut self.screenshot.levels, levels, label)
                .on_hover_text(hint);
        }
        let enabled = !self.screenshot.selection || selected > 0;
        for (label, target) in [
            ("Screenshot to File...", ShotTarget::File),
            ("Screenshot to Clipboard", ShotTarget::Clipboard),
        ] {
            if ui
                .add_enabled(enabled, egui::Button::new(label))
                .on_hover_text("What the filters show, on black")
                .on_disabled_hover_text("Select tiles first, or untick Screenshot Selection Only")
                .clicked()
            {
                chosen = Some(PaneAction::Screenshot(target));
            }
        }
        chosen
    }

    /// Pictures the map shown in a pane and puts the picture where `target` says.
    fn screenshot(&mut self, ctx: &egui::Context, pane: usize, target: ShotTarget) {
        let (Some(tab), Some(env)) = (self.workspace.shown_mut(pane), &mut self.env) else {
            return;
        };
        let tab = MapTab::from(tab);
        let path = match target {
            ShotTarget::File => {
                let name = tab.doc.path().and_then(Path::file_stem);
                let name = name.map_or_else(|| "untitled".into(), |name| name.to_string_lossy());
                let dialog = rfd::FileDialog::new()
                    .set_title("Save screenshot")
                    .add_filter("PNG image", &["png"])
                    .set_file_name(format!("{name}.png"));
                match dialog.save_file() {
                    Some(path) => Some(path),
                    None => return,
                }
            }
            ShotTarget::Clipboard => None,
        };
        let picture = match tab.screenshot(env, &self.visibility, self.multi_z, self.screenshot) {
            Ok(picture) => picture,
            Err(error) => {
                self.errors.push(error);
                return;
            }
        };
        match path {
            Some(path) => {
                if let Err(error) = picture.save_png(&path) {
                    self.errors
                        .push(format!("Saving {}: {error}", path.display()));
                }
            }
            None => {
                let size = [picture.width as usize, picture.height as usize];
                ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied(
                    size,
                    &picture.rgba,
                ));
            }
        }
    }

    /// Resizes an open map, as one undo step.
    fn resize_map(&mut self, map: DocId, size: Coord3) {
        self.end_strokes(map);
        let Some(env) = &self.env else {
            return;
        };
        if let Some(&view) = self.workspace.views_of(map).first()
            && let Some(tab) = self.workspace.tab_mut(view)
        {
            let tx = resize(tab.doc.map(), size, &env.defaults);
            self.errors
                .extend(edit_error(tab.doc.apply("Resize Map", tx)));
        }
    }

    /// What the window shows without an environment: the ones used lately, and their maps.
    fn start_screen(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut open = false;
        let mut env = None;
        let mut map = None;
        egui::ScrollArea::vertical()
            .id_salt("start")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 8.0);
                    ui.label("Open an environment (.dme) to begin.");
                    ui.add_space(8.0);
                    open = ui
                        .add(egui::Button::new("Open...").shortcut_text("Ctrl+O"))
                        .clicked();
                    // Those whose environment is among the recent ones.
                    let maps: Vec<(&PathBuf, &PathBuf)> = self
                        .settings
                        .recent_maps
                        .iter()
                        .filter_map(|map| Some((map, self.settings.env_of(map)?)))
                        .collect();
                    // One width for both lists, so their paths start in line.
                    let envs = &self.settings.recent_envs;
                    let paths = envs.iter().chain(maps.iter().map(|&(map, _)| map));
                    let names: Vec<String> = paths.map(|path| path.display().to_string()).collect();
                    let width = list_width(ui, &names);
                    if !envs.is_empty() {
                        ui.separator();
                        left_aligned(ui, width, |ui| {
                            ui.strong("Recent environments");
                            for dme in envs {
                                if ui.button(dme.display().to_string()).clicked() {
                                    env = Some(dme.clone());
                                }
                            }
                        });
                    }
                    if !maps.is_empty() {
                        ui.separator();
                        left_aligned(ui, width, |ui| {
                            ui.strong("Recent maps");
                            for (path, dme) in maps {
                                if ui
                                    .button(path.display().to_string())
                                    .on_hover_text(format!("In {}", dme.display()))
                                    .clicked()
                                {
                                    map = Some((path.clone(), dme.clone()));
                                }
                            }
                        });
                    }
                });
            });
        if open {
            self.open_dialog(&ctx);
        }
        if let Some(dme) = env {
            self.load_env(&ctx, &dme);
        }
        if let Some((path, dme)) = map {
            if path.is_file() {
                self.load_env(&ctx, &dme);
                // Queued until the environment is there.
                self.open_map(&ctx, &path);
            } else {
                self.errors
                    .push(format!("There is no file {}", path.display()));
            }
        }
    }

    /// Does what was chosen for a pane, which takes the focus.
    fn pane_action(&mut self, ctx: &egui::Context, index: usize, action: PaneAction) {
        self.focus_pane(index);
        match action {
            PaneAction::Available => self.available = Some(AvailableMaps::default()),
            PaneAction::Open => self.open_dialog(ctx),
            PaneAction::New => self.new_map_dialog(),
            PaneAction::Scratchpad => {
                self.open_scratchpad_in(index);
            }
            PaneAction::Layout(layout) => self.set_layout(layout),
            PaneAction::Close => self.close_pane(index),
            PaneAction::Show(map) => self.show_map(index, map),
            PaneAction::Recent(path) => self.open_map_in(ctx, &path, index),
            PaneAction::Resize(map, size) => self.resize_map(map, size),
            PaneAction::Screenshot(target) => self.screenshot(ctx, index, target),
        }
    }

    /// Opens the New Map window.
    fn new_map_dialog(&mut self) {
        self.size_dialog = Some(SizeDialog {
            resize: None,
            size: [255, 255, 1],
        });
    }

    /// The toolbar and the panes of maps.
    fn central(&mut self, ui: &mut egui::Ui) {
        if self.env.is_none() && self.workspace.is_empty() {
            self.start_screen(ui);
            return;
        }
        self.toolbar(ui);
        ui.separator();
        self.prepare_views();
        self.mapmanip.update(ui.ctx(), &mut self.workspace);
        self.reveal_pending();
        self.panes(ui);
    }

    /// The panes, as the layout arranges them, and the borders between them.
    fn panes(&mut self, ui: &mut egui::Ui) {
        let space = ui.available_rect_before_wrap();
        let layout = self.workspace.layout();
        let size = space.size().max(egui::Vec2::splat(1.0));
        let min = Splits {
            x: (MIN_PANE.x + PANE_GAP / 2.0) / size.x,
            y: (MIN_PANE.y + PANE_GAP / 2.0) / size.y,
        };
        // Shown within bounds; the borders themselves only move when dragged, so shrinking the
        // window and growing it again leaves them where they were.
        let splits = self.splits.clamped(min);
        let x = |at: f32| space.left() + at * space.width();
        let y = |at: f32| space.top() + at * space.height();
        // Half the gap is taken from each side of a border, none from the edges of the space.
        let inset = |at: f32| {
            if at > 0.0 && at < 1.0 {
                PANE_GAP / 2.0
            } else {
                0.0
            }
        };
        for (index, area) in layout.areas(splits).into_iter().enumerate() {
            // A pane's menu may have changed the layout; the rest is drawn next frame.
            if self.workspace.layout() != layout {
                ui.ctx().request_repaint();
                break;
            }
            let rect = egui::Rect::from_min_max(
                egui::pos2(
                    x(area.left) + inset(area.left),
                    y(area.top) + inset(area.top),
                ),
                egui::pos2(
                    x(area.right) - inset(area.right),
                    y(area.bottom) - inset(area.bottom),
                ),
            );
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt(("pane", index))
                    .max_rect(rect),
            );
            child.shrink_clip_rect(rect);
            self.pane(&mut child, index);
        }
        let half = PANE_GAP / 2.0;
        // Each border's handle, and which of the splits dragging it moves.
        let mut handles: Vec<(egui::Rect, bool, bool)> = layout
            .borders(splits)
            .into_iter()
            .map(|border| match border.axis {
                Axis::Vertical => {
                    let across = x(border.at) - half..=x(border.at) + half;
                    let along = y(border.from)..=y(border.to);
                    (egui::Rect::from_x_y_ranges(across, along), true, false)
                }
                Axis::Horizontal => {
                    let across = y(border.at) - half..=y(border.at) + half;
                    let along = x(border.from)..=x(border.to);
                    (egui::Rect::from_x_y_ranges(along, across), false, true)
                }
            })
            .collect();
        // Where the borders of a grid cross, both are dragged at once. Last, so it is on top.
        if layout == PaneLayout::Grid {
            let center = egui::pos2(x(splits.x), y(splits.y));
            let rect = egui::Rect::from_center_size(center, egui::Vec2::splat(PANE_GAP * 1.5));
            handles.push((rect, true, true));
        }
        for (index, (rect, moves_x, moves_y)) in handles.into_iter().enumerate() {
            let id = ui.scope_id().with(("border", index));
            let cursor = match (moves_x, moves_y) {
                (true, true) => egui::CursorIcon::Move,
                (true, false) => egui::CursorIcon::ResizeHorizontal,
                _ => egui::CursorIcon::ResizeVertical,
            };
            let response = ui
                .interact(rect, id, egui::Sense::click_and_drag())
                .on_hover_and_drag_cursor(cursor);
            if response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                let to = Splits {
                    x: (pointer.x - space.left()) / size.x,
                    y: (pointer.y - space.top()) / size.y,
                }
                .clamped(min);
                if moves_x {
                    self.splits.x = to.x;
                }
                if moves_y {
                    self.splits.y = to.y;
                }
                ui.ctx().request_repaint();
            }
            if response.double_clicked() {
                let middle = Splits::default();
                if moves_x {
                    self.splits.x = middle.x;
                }
                if moves_y {
                    self.splits.y = middle.y;
                }
                ui.ctx().request_repaint();
            }
            // The crossing has no line of its own.
            if moves_x && moves_y {
                continue;
            }
            let stroke = if response.hovered() || response.dragged() {
                egui::Stroke::new(2.0, ui.visuals().widgets.active.fg_stroke.color)
            } else {
                ui.visuals().widgets.noninteractive.bg_stroke
            };
            if moves_x {
                ui.painter().vline(rect.center().x, rect.y_range(), stroke);
            } else {
                ui.painter().hline(rect.x_range(), rect.center().y, stroke);
            }
        }
        ui.advance_cursor_after_rect(space);
    }

    /// Gives the views shown the current tool and the search's filter.
    fn prepare_views(&mut self) {
        let tool = self.tool.current();
        let panes = self.workspace.panes().len();
        for pane in 0..panes {
            if let Some(tab) = self.workspace.shown_mut(pane) {
                MapTab::from(tab).set_tool(tool);
            }
        }
        // The search's filter applies to the map it searched, the focused one, in every view of
        // it.
        let mut searched = None;
        let mut filter = &AtomFilter::Off;
        if let Some(env) = &self.env
            && let Some(tab) = self.workspace.focused_mut()
        {
            searched = Some(tab.doc_id);
            filter = self.search.atom_filter(&tab.into(), &env.env);
        }
        for pane in 0..panes {
            if let Some(tab) = self.workspace.shown_mut(pane) {
                let mut tab = MapTab::from(tab);
                let own = Some(tab.map) == searched;
                tab.set_atom_filter(if own { filter } else { &AtomFilter::Off });
            }
        }
        if let Some(env) = &self.env {
            let tab = self.workspace.focused_mut().map(MapTab::from);
            self.connect.update_preview(tab, env, &self.visibility);
            let tab = self.workspace.focused_mut().map(MapTab::from);
            self.decals.update_preview(tab, env, &self.visibility);
        }
    }

    /// One pane: its tabs and the map shown.
    fn pane(&mut self, ui: &mut egui::Ui, index: usize) {
        if index >= self.workspace.panes().len() {
            return;
        }
        // Any click in a pane focuses it, and then does what it does there.
        if index != self.workspace.focused()
            && ui.input(|i| i.pointer.any_pressed())
            && ui.rect_contains_pointer(ui.max_rect())
        {
            self.focus_pane(index);
            ui.ctx().request_repaint();
        }
        ui.push_id(("pane", index), |ui| {
            let layout = self.workspace.layout();
            self.tab_bar(ui, index);
            // Its menu may have changed the layout; the panes are drawn again next frame.
            if self.workspace.layout() != layout {
                return;
            }
            let focused = index == self.workspace.focused();
            let line = ui.separator().rect;
            if focused && self.workspace.panes().len() > 1 {
                let stroke = egui::Stroke::new(2.0, ui.visuals().selection.bg_fill);
                ui.painter().hline(line.x_range(), line.center().y, stroke);
            }
            if self.workspace.panes()[index].shown().is_none() {
                self.empty_pane(ui, index);
                return;
            }
            let (Some(tab), Some(env)) = (self.workspace.shown_mut(index), &mut self.env) else {
                return;
            };
            let edit = EditInput {
                visibility: &self.visibility,
                multi_z: self.multi_z,
                lighting: self.settings.lighting,
                aim: self.aim_dir,
                ellipse: self.ellipse,
                prefab: env.env.placeable(self.inspector.selected_prefab.as_ref()),
                picked: self.inspector.picked_on(tab.doc_id),
                clipboard: self.clipboard.as_ref(),
                focused,
                routes: if focused {
                    self.connect.previews(tab.doc_id)
                } else {
                    Vec::new()
                },
                decals: if focused {
                    self.decals.preview(tab.doc_id)
                } else {
                    &[]
                },
                manip: self.mapmanip.shown(tab.doc_id),
            };
            let output = MapTab::from(tab).show(ui, env, &edit);
            // A pick or paste is about the map it was made in.
            if output.picked.is_some() || output.paste.is_some() {
                self.focus_pane(index);
            }
            let ctx = ui.ctx().clone();
            self.take_output(&ctx, output);
        });
    }

    /// What a pane without tabs offers.
    fn empty_pane(&mut self, ui: &mut egui::Ui, index: usize) {
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .id_salt("empty")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 4.0);
                    ui.label("Open a map to show it here.");
                    ui.add_space(8.0);
                    let others = self.open_map_items(ui, index);
                    let open = self.open_items(ui);
                    chosen = others.or(open).or(self.recent_items(ui));
                });
            });
        if let Some(action) = chosen {
            self.pane_action(ui.ctx(), index, action);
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
            // An option of the Add tool alone.
            if self.tool.current() == Tool::Add {
                ui.toggle_value(&mut self.aim_dir, "Aim Dir").on_hover_text(
                    "Add picks the dir by the mouse's place in the tile: the nearest edge for an \
                     icon with 4 dirs, a 3×3 grid for one with 8 (its middle keeps the prefab's \
                     dir).\nHolding Ctrl does the same.",
                );
                ui.separator();
            }
            // The Circle tool's ellipse.
            if self.tool.current() == Tool::Circle {
                let max = Ellipse::MAX_SIZE;
                let ellipse = &mut self.ellipse;
                ui.weak("W");
                ui.add(egui::DragValue::new(&mut ellipse.width).range(1..=max))
                    .on_hover_text("Width in tiles");
                ui.weak("H");
                ui.add(egui::DragValue::new(&mut ellipse.height).range(1..=max))
                    .on_hover_text("Height in tiles");
                ui.weak("Band");
                ui.add(egui::DragValue::new(&mut ellipse.band).range(0..=max))
                    .on_hover_text("How many tiles thick the ring is; 0 fills it");
                ui.separator();
            }
            let env = self.env.as_ref();
            match &self.inspector.selected_prefab {
                Some(prefab) if env.is_some_and(|env| env.env.is_abstract(&prefab.path)) => {
                    ui.colored_label(ui.visuals().warn_fg_color, ABSTRACT_HINT);
                    // Cut to the space left, shown whole on hover: a long one would widen the
                    // central area past its space, under the right panel.
                    ui.add(
                        egui::Label::new(egui::RichText::new(&prefab.path).monospace()).truncate(),
                    );
                }
                Some(prefab) => {
                    ui.weak("Placing:");
                    ui.add(
                        egui::Label::new(egui::RichText::new(format_prefab(prefab)).monospace())
                            .truncate(),
                    );
                }
                None => {
                    ui.weak("Select a type or prefab to place.");
                }
            }
        });
    }

    /// Open Available Map: every map of the environment. A double click opens one; clicks select
    /// (with Shift a range, with Ctrl one more or less) and Open opens the selected ones.
    fn available_maps_window(&mut self, ctx: &egui::Context) {
        let (Some(state), Some(env)) = (&mut self.available, &mut self.env) else {
            return;
        };
        let mut open = true;
        // The maps to open.
        let mut chosen: Vec<PathBuf> = Vec::new();
        let root = env.env.root_dir().to_owned();
        let relative = |path: &Path| {
            path.strip_prefix(&root)
                .unwrap_or(path)
                .display()
                .to_string()
        };
        let recent: Vec<PathBuf> = self.settings.recent_maps_under(&root).cloned().collect();
        egui::Window::new("Open Available Map")
            .open(&mut open)
            .default_size([500.0, 600.0])
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut state.filter)
                        .hint_text("Filter")
                        .desired_width(f32::INFINITY),
                )
                .request_focus();
                let filter = state.filter.to_lowercase();
                let selected = &mut state.selected;
                // Shortcuts to the maps last used; a filter searches all maps, so they make way.
                if filter.is_empty() && !recent.is_empty() {
                    let height = ui.available_height() * 0.4;
                    egui::CollapsingHeader::new(format!("Recent maps ({})", recent.len()))
                        .id_salt("recent_maps")
                        .default_open(true)
                        .show(ui, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("recent")
                                .max_height(height)
                                .auto_shrink([false, true])
                                .show(ui, |ui| {
                                    for (index, path) in recent.iter().enumerate() {
                                        let name = relative(path);
                                        map_row(ui, &recent, index, &name, selected, &mut chosen);
                                    }
                                });
                        });
                    ui.separator();
                }
                let (maps, names): (Vec<PathBuf>, Vec<String>) = env
                    .available_maps()
                    .iter()
                    .map(|path| (path.clone(), relative(path)))
                    .filter(|(_, name)| name.to_lowercase().contains(&filter))
                    .unzip();
                if filter.is_empty() {
                    ui.label(format!("All maps ({})", maps.len()));
                } else {
                    ui.label(format!("Matching maps ({})", maps.len()));
                }
                // Room under the list for the button.
                let below = ui.spacing().interact_size.y + 4.0 * ui.spacing().item_spacing.y;
                let height = (ui.available_height() - below).max(0.0);
                let row_height = ui.spacing().interact_size.y;
                egui::ScrollArea::vertical()
                    .id_salt("all")
                    .max_height(height)
                    .auto_shrink(false)
                    .show_rows(ui, row_height, maps.len(), |ui, range| {
                        for index in range {
                            map_row(ui, &maps, index, &names[index], selected, &mut chosen);
                        }
                    });
                ui.separator();
                let count = selected.items().len();
                let label = match count {
                    0 | 1 => "Open".to_owned(),
                    _ => format!("Open {count} Maps"),
                };
                let button = ui
                    .add_enabled(count > 0, egui::Button::new(label))
                    .on_hover_text("Shift+click selects a range, Ctrl+click one more or less");
                // Enter opens the only map the filter leaves, or else the selected ones.
                let enter = ui.input(|i| i.key_pressed(Key::Enter));
                if enter && !filter.is_empty() && maps.len() == 1 {
                    chosen = vec![maps[0].clone()];
                } else if button.clicked() || enter {
                    chosen = selected.items().to_vec();
                }
            });
        if !chosen.is_empty() {
            self.available = None;
            for path in chosen {
                self.open_map(ctx, &path);
            }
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
            .filter(|&map| self.workspace.doc(map).is_some());
        if dialog.resize.is_some() && resizing.is_none() {
            // Its map was closed.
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
                if let Some(doc) = resizing.and_then(|map| self.workspace.doc(map)) {
                    let old = doc.map().size();
                    if x < old.x || y < old.y || z < old.z {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            "Tiles beyond the new size will be removed (undo brings them back).",
                        );
                    }
                    ui.weak(
                        "The map grows or shrinks at the top, the right and the last z-levels.",
                    );
                    ui.weak("New tiles get the turf and area of the bottom right corner.");
                } else {
                    ui.weak(format!(
                        "New tiles get {} and {}.",
                        env.defaults.turf.path, env.defaults.area.path
                    ));
                }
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
            Some(map) => self.resize_map(map, size),
            None => match new_map(size, &env.defaults) {
                Ok(map) => {
                    self.end_focused_stroke();
                    let pane = self.workspace.focused();
                    self.workspace.open(pane, Document::new(map), MapView::new);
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
        // The version, so users can tell which release they run.
        let mut title = concat!("SleepyDMM ", env!("CARGO_PKG_VERSION")).to_owned();
        if let Some(env) = &self.env {
            title = format!("{title} - {}", env.name());
        }
        if let Some((_, doc)) = self.workspace.current() {
            title = format!("{title} - {}", self.map_title(doc));
        }
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn run_bench(&mut self, ctx: &egui::Context, dt: Duration) {
        let Some(bench) = &mut self.bench else { return };
        ctx.request_repaint();
        let Some(tab) = self.workspace.focused_mut() else {
            return;
        };
        let mut tab = MapTab::from(tab);
        if tab.view.building {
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
                tab.view.quads_drawn,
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

/// A map in one of the Open Available Map window's lists: `list[index]`, shown as `name`. A
/// double click puts it in `chosen`; other clicks change the selection.
fn map_row(
    ui: &mut egui::Ui,
    list: &[PathBuf],
    index: usize,
    name: &str,
    selected: &mut ListSelection<PathBuf>,
    chosen: &mut Vec<PathBuf>,
) {
    let response = ui.selectable_label(selected.contains(&list[index]), name);
    if response.double_clicked() {
        *chosen = vec![list[index].clone()];
    } else if response.clicked() {
        let modifiers = ui.input(|i| i.modifiers);
        let how = if modifiers.shift {
            ListClick::Range
        } else if modifiers.command {
            ListClick::Toggle
        } else {
            ListClick::Only
        };
        selected.click(list, index, how);
    }
}

/// The submenu of pane layouts, with `current` checked. Returns the one chosen.
fn layout_menu(ui: &mut egui::Ui, current: PaneLayout) -> Option<PaneLayout> {
    let mut chosen = None;
    ui.menu_button("Layout", |ui| {
        for layout in PaneLayout::ALL {
            let mut item = check_item(layout.name(), layout == current);
            // Ctrl+\ goes between a single pane and the others.
            if layout == PaneLayout::Single && current != PaneLayout::Single {
                item = item.shortcut_text("Ctrl+\\");
            }
            if ui.add(item).clicked() {
                chosen = Some(layout);
            }
        }
    });
    chosen
}

/// The width of a list of buttons with these labels.
fn list_width(ui: &egui::Ui, labels: &[String]) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let widest = labels
        .iter()
        .map(|label| {
            let color = ui.visuals().text_color();
            let text = ui
                .painter()
                .layout_no_wrap(label.clone(), font.clone(), color);
            text.size().x
        })
        .fold(0.0, f32::max);
    widest + 2.0 * ui.spacing().button_padding.x
}

/// A column of left-aligned widgets, itself centred if it is `width` wide.
fn left_aligned(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    let margin = ((ui.available_width() - width) / 2.0).max(0.0);
    ui.horizontal(|ui| {
        ui.add_space(margin);
        ui.vertical(add);
    });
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
        // A benchmark stays off the network.
        if self.bench.is_none() {
            self.update.poll(&ctx, &mut self.settings);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.exit_confirmed {
            self.flush_scratchpad();
            if self.workspace.docs().any(|(_, doc)| doc.is_modified()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.request_close(&ctx, CloseAction::Exit);
            }
        }
        // Loading an environment takes over the window: the maps still open are about to close,
        // so nothing more is to be done to them.
        if let Some(loading) = &self.env_loading {
            let name = file_name(&loading.path);
            egui::CentralPanel::default_margins()
                .show(ui, |ui| self.loading_screen.show(ui, &name));
            // Keeps the spinner turning, and notices when it is over.
            ctx.request_repaint_after(Duration::from_millis(50));
            self.unsaved_dialog(&ctx);
            self.autosave_scratchpad(&ctx);
            self.errors_window(&ctx);
            self.update_title(&ctx);
            return;
        }
        // Edits can come after other views of the map were drawn: draw those again.
        let revisions =
            |app: &SleepyApp| -> u64 { app.workspace.docs().map(|(_, doc)| doc.revision()).sum() };
        let before = revisions(self);
        self.shortcuts(&ctx);
        if !self.map_loading.is_empty() {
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
                    let current = self.workspace.focused_mut().map(MapTab::from);
                    self.inspector.sync(current.as_ref());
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
                                        (TopRight::Tile, "Tile"),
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
                                            &mut self.workspace,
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
                                            self.workspace.focused_mut().map(MapTab::from).as_mut(),
                                            env.env
                                                .placeable(self.inspector.selected_prefab.as_ref()),
                                            &env.env,
                                            &env.defaults,
                                        );
                                    }
                                    TopRight::Tile => {
                                        output = self.tile_inspector.show(
                                            ui,
                                            env,
                                            &mut self.workspace,
                                            &self.visibility,
                                            scale,
                                        );
                                    }
                                }
                            })
                        });
                    egui::CentralPanel::default_margins().show(ui, |ui| {
                        scaled_panel_contents(ui, &mut self.vars_text, |ui, _| {
                            if let Some(error) =
                                self.inspector.show_vars(ui, env, &mut self.workspace)
                            {
                                self.errors.push(error);
                            }
                            if let Some(query) = self.inspector.search.take() {
                                output.search = Some(query);
                            }
                            if let Some(definition) = self.inspector.definition.take() {
                                output.definition = Some(definition);
                            }
                        })
                    });
                    Some(output)
                })
            });
        if let Some(output) = right.inner {
            self.take_output(&ctx, output);
        }

        // Fixed, like the side panels: anything too wide is cut off rather than widening the
        // map panes under the right panel (the map is painted above the panels).
        egui::CentralPanel::default_margins()
            .show(ui, |ui| fixed_panel_contents(ui, |ui| self.central(ui)));

        self.available_maps_window(&ctx);
        self.size_window(&ctx);
        self.replace_base_window(&ctx);
        self.unknown_types_windows(&ctx);
        self.connect_windows(&ctx);
        self.unsaved_dialog(&ctx);
        self.autosave_scratchpad(&ctx);
        self.errors_window(&ctx);
        self.about_window(&ctx);
        self.update_title(&ctx);
        self.run_bench(&ctx, dt);
        if revisions(self) != before {
            ctx.request_repaint();
        }
    }
}
