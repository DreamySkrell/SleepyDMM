//! A view of an open map ([`MapView`]: camera, chunk cache, the egui meshes built from it, tool
//! state and selection) and, paired with the map it shows, [`MapTab`]. Views of one map share its
//! document.
//!
//! Input follows StrongDMM (`canvas/control.go`, `canvas_camera.go`): the middle mouse button, or
//! Space with the left button, pans; each wheel notch zooms by √2 around the mouse; Ctrl+Up/Down
//! change the z-level. The left button is for tools: pressing, dragging and releasing it drives
//! the selected tool (`sleepydmm_core::tools`), with Alt, Ctrl and Shift read as it goes. The
//! right button opens the tile menu (`tile_menu`).
//!
//! The map is drawn on its own egui layer with a pan/zoom transform, so the cached meshes are
//! added as they are each frame instead of being copied and transformed.

mod comments;
mod tile_menu;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Id, Key, KeyboardShortcut, LayerId, Mesh, Modifiers, PointerButton, Pos2, Rect,
    Sense, Shape, Stroke, StrokeKind, Vec2, emath::TSTransform,
};
use sleepydmm_core::Document;
use sleepydmm_core::autoconnect::Plan;
use sleepydmm_core::clipboard::Clipboard;
use sleepydmm_core::doc_comments::without_comments;
use sleepydmm_core::env::DrawOrder;
use sleepydmm_core::map::{Coord3, EditError, GridMap, Prefab};
use sleepydmm_core::orient::{Orientation, Report, orient_map};
use sleepydmm_core::screenshot::{self, Levels, MULTI_Z_SHADOW_ALPHA, Picture, Shot};
use sleepydmm_core::search::Query;
use sleepydmm_core::selection::Selection;
use sleepydmm_core::shapes::Ellipse;
use sleepydmm_core::tools::{AtomRef, Mark, Preview, Tool, ToolInput, ToolMods, ToolState};
use sleepydmm_core::var_input::{dir_label, prefab_dir, step_dir};
use sleepydmm_core::view::{
    self, AtomFilter, Camera, ChunkCache, ChunkId, Lighting, Point, Visibility, map_world_size,
    tile_at,
};
use sleepydmm_core::workspace::{DocId, Tab, ViewId};

use crate::connect::Connect;
use crate::env_state::{EnvState, file_name};
use crate::panel_text::{POINTS_PER_NOTCH, wheel_points};

/// Time per frame spent building chunks; the rest is built over the next frames.
const BUILD_BUDGET: Duration = Duration::from_millis(12);
/// Darkens the z-levels drawn below the current one, as StrongDMM's multi-Z rendering.
/// The pane menu's screenshot choices.
#[derive(Debug, Clone, Copy)]
pub struct ShotOptions {
    /// Only the selected tiles.
    pub selection: bool,
    /// 16 pixels a tile.
    pub half: bool,
    pub levels: Levels,
}

const MULTI_Z_SHADOW: Color32 = Color32::from_black_alpha(MULTI_Z_SHADOW_ALPHA);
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
/// Outlines what routing is to connect, and what it can't.
const ROUTE_TARGET: Color32 = Color32::from_rgb(255, 80, 255);
const ROUTE_FAILED: Color32 = Color32::RED;
/// Opacity of the pipes routing would lay.
const ROUTE_OPACITY: f32 = 0.7;
/// Outlines the submaps a mapmanip preview inserted.
const MANIP_BORDER: Color32 = Color32::from_rgb(255, 220, 0);
/// Screen points: mapmanip labels' text size, and their outlines' width.
const MANIP_TEXT: f32 = 13.0;
const MANIP_WIDTH: f32 = 2.0;

/// A mapmanip preview to draw in place of the map: the map as the manipulations left it.
pub struct ManipShown<'a> {
    pub map: &'a GridMap,
    /// Changes whenever `map` does.
    pub generation: u64,
    /// The submaps inserted, to outline: their corners and a label, in the order inserted (so
    /// one inside another comes after it).
    pub regions: &'a [(Coord3, Coord3, String)],
    pub outlines: bool,
}

impl ManipShown<'_> {
    /// The innermost inserted submap holding `coord`, by its place in `regions`.
    pub fn region_at(&self, coord: Coord3) -> Option<usize> {
        self.regions.iter().rposition(|(a, b, _)| {
            (a.x..=b.x).contains(&coord.x)
                && (a.y..=b.y).contains(&coord.y)
                && (a.z..=b.z).contains(&coord.z)
        })
    }
}

/// What the map view needs from the rest of the editor to run tools.
pub struct EditInput<'a> {
    pub visibility: &'a Visibility,
    pub multi_z: bool,
    /// Draw the map as lit in game (View > Lighting).
    pub lighting: bool,
    /// The prefab Add, Fill and Replace place.
    pub prefab: Option<&'a Prefab>,
    /// The atom picked on this map whose vars are shown (instance mode): the dir control turns
    /// it rather than the prefab to place.
    pub picked: Option<&'a Prefab>,
    /// The toolbar's Aim Dir toggle.
    pub aim: bool,
    /// What the Circle tool places.
    pub ellipse: Ellipse,
    /// The clipboard, shared by all maps.
    pub clipboard: Option<&'a Clipboard>,
    /// This view is in the focused pane, so it takes the keyboard.
    pub focused: bool,
    /// What the routing of Autopipe and Autowire would do here, to show.
    pub routes: Vec<&'a Plan>,
    /// Tiles to show as Autodecals would leave them.
    pub decals: &'a [(Coord3, Vec<Prefab>)],
    /// A mapmanip preview of this map, to show in its place.
    pub manip: Option<ManipShown<'a>>,
}

/// What happened in the map view this frame that the rest of the editor acts on.
#[derive(Default)]
pub struct TabOutput {
    /// The atom Pick, Move or the tile menu picked.
    pub picked: Option<AtomRef>,
    pub error: Option<String>,
    /// Tiles copied or cut, for the clipboard.
    pub copied: Option<Clipboard>,
    /// Paste here (tile menu).
    pub paste: Option<Coord3>,
    /// The tool to switch to (Select, after pasting).
    pub tool: Option<Tool>,
    /// A search to run (tile menu).
    pub search: Option<Query>,
    /// A type to open Replace Base Type on.
    pub replace_base: Option<String>,
    /// A file and line to open in VS Code (the tile menu's Go to Definition).
    pub definition: Option<(PathBuf, u32)>,
    /// A tool to open on the selection (tile menu).
    pub connect: Option<Connect>,
    /// Open Autodecals (tile menu).
    pub autodecals: bool,
    /// A tile to show in the tile inspector (tile menu).
    pub inspect: Option<Coord3>,
    /// The mapmanip preview's submap whose source to open, by its place in
    /// [`ManipShown::regions`] (tile menu).
    pub manip_source: Option<usize>,
    /// Stop the mapmanip preview (tile menu, status bar).
    pub stop_manip: bool,
    /// Turn the picked atom, or the prefab to place, to this dir (status bar).
    pub turn: Option<i32>,
}

impl TabOutput {
    pub fn merge(&mut self, other: TabOutput) {
        self.picked = other.picked.or(self.picked.take());
        self.error = other.error.or(self.error.take());
        self.copied = other.copied.or(self.copied.take());
        self.paste = other.paste.or(self.paste.take());
        self.tool = other.tool.or(self.tool.take());
        self.search = other.search.or(self.search.take());
        self.replace_base = other.replace_base.or(self.replace_base.take());
        self.definition = other.definition.or(self.definition.take());
        self.connect = other.connect.or(self.connect.take());
        self.autodecals |= other.autodecals;
        self.inspect = other.inspect.or(self.inspect.take());
        self.manip_source = other.manip_source.or(self.manip_source.take());
        self.stop_manip |= other.stop_manip;
        self.turn = other.turn.or(self.turn.take());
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
    /// Rotate or flip the selection, or the tile's atoms.
    Orient(Orientation),
}

/// The rotations and flips offered, with their shortcuts.
pub const ORIENTATIONS: [(Orientation, &str); 4] = [
    (Orientation::CLOCKWISE, "R"),
    (Orientation::ANTICLOCKWISE, "Shift+R"),
    (Orientation::FLIP_HORIZONTAL, "H"),
    (Orientation::FLIP_VERTICAL, "V"),
];

/// What the rotate and flip items do.
pub const ORIENT_HELP: &str = "On the selection (Select tool), turning it about its centre, or     else the atoms of the tile last under the mouse. Dirs, pixel offsets and types named by a dir     turn too; the status bar lists what may need fixing by hand";

/// What the last rotation or flip left to check, and which of each message's tiles Show goes to
/// next.
pub struct TurnReport {
    name: &'static str,
    report: Report,
    next: HashMap<String, usize>,
}

/// What one view of a map keeps to itself.
pub struct MapView {
    pub camera: Camera,
    pub z: i32,
    chunks: ChunkCache,
    /// Meshes of each chunk seen so far, with the chunk version they were built from.
    meshes: HashMap<ChunkId, ChunkMeshes>,
    needs_fit: bool,
    /// Wheel movement not yet turned into zoom steps.
    wheel: f32,
    /// Wheel movement over the z-level arrows not yet turned into z-level steps.
    z_wheel: f32,
    /// Wheel movement over the dir arrows not yet turned into turns.
    dir_wheel: f32,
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
    /// The mouse was over the map view last frame.
    pointer_inside: bool,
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
    /// The map comments of the z-level on show.
    comments: Option<comments::Comments>,
    /// What a mapmanip preview of the map is drawn from, while one is shown.
    manip: Option<ManipLayer>,
    /// What the last rotation or flip in this view left to check.
    pub turn_report: Option<TurnReport>,
    /// The map's lighting while View > Lighting is on, and the environment it is of
    /// ([`EnvState::id`]).
    lighting: Option<(u64, Lighting)>,
}

/// What the status bar's dir control shows.
#[derive(Clone, Copy)]
struct DirShown {
    current: Option<i32>,
    /// How many dirs the icon state has.
    count: u32,
    /// Of the picked atom, not the prefab to place.
    picked: bool,
}

/// The meshes of a chunk, and the chunk and light versions they were built from.
struct ChunkMeshes {
    version: u64,
    light: u64,
    meshes: OrderedMeshes,
    /// The meshes without map comments, for when the chunk's level is drawn below the one on
    /// show: `None` until then, `Some(None)` if the chunk has no comments.
    below: Option<Option<OrderedMeshes>>,
}

/// Meshes in draw order, each of quads of one draw order, so chunks can be painted together.
type OrderedMeshes = Vec<(DrawOrder, Arc<Mesh>)>;

/// The chunks and meshes of a mapmanip preview, drawn in place of the map's own.
struct ManipLayer {
    /// [`ManipShown::generation`] the chunks are of.
    generation: u64,
    chunks: ChunkCache,
    meshes: HashMap<ChunkId, ChunkMeshes>,
}

/// Tiles in focus, and the runs of tiles outside them for a map of `size`, to dim.
struct Focus {
    tiles: Selection,
    size: Coord3,
    outside: Vec<(i32, i32, i32)>,
}

impl MapView {
    pub fn new(doc: &Document) -> MapView {
        MapView {
            camera: Camera::default(),
            z: 1,
            chunks: ChunkCache::new(doc.map().size()),
            meshes: HashMap::new(),
            needs_fit: true,
            wheel: 0.0,
            z_wheel: 0.0,
            dir_wheel: 0.0,
            hovered: None,
            last_hovered: None,
            menu_tile: None,
            quick_drag: false,
            hover_world: None,
            pointer_inside: false,
            hovered_atom: None,
            tools: ToolState::default(),
            building: true,
            quads_drawn: 0,
            view_rect: Rect::NOTHING,
            flash: None,
            focus_tiles: None,
            comments: None,
            manip: None,
            turn_report: None,
            lighting: None,
        }
    }

    /// The single atoms the view hides.
    pub fn atom_filter(&self) -> &AtomFilter {
        self.chunks.atom_filter()
    }

    /// A new view of the same map, starting where `from` is looking.
    pub fn beside(doc: &Document, from: &MapView) -> MapView {
        MapView {
            camera: from.camera,
            z: from.z,
            needs_fit: from.needs_fit,
            ..MapView::new(doc)
        }
    }
}

/// A map's name for tabs and titles, with a `*` if it is modified.
pub fn doc_title(doc: &Document) -> String {
    let name = doc
        .path()
        .map(file_name)
        .unwrap_or_else(|| "untitled".to_owned());
    if doc.is_modified() {
        format!("{name}*")
    } else {
        name
    }
}

/// True if the map's file is `path`, however either is written.
pub fn is_same_file(doc: &Document, path: &Path) -> bool {
    let canonical = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| PathBuf::from(p));
    doc.path()
        .is_some_and(|own| canonical(own) == canonical(path))
}

/// The error to report for an edit, if it failed. Views redraw what edits change by themselves
/// (`ChunkCache::sync`).
pub fn edit_error<T>(result: Result<T, EditError>) -> Option<String> {
    result.err().map(|error| format!("Edit failed: {error}"))
}

/// A view with the map it shows.
pub struct MapTab<'a> {
    id: ViewId,
    /// The map, which other views may show too.
    pub map: DocId,
    pub doc: &'a mut Document,
    pub view: &'a mut MapView,
}

impl<'a> From<Tab<'a, MapView>> for MapTab<'a> {
    fn from(tab: Tab<'a, MapView>) -> MapTab<'a> {
        MapTab {
            id: tab.id,
            map: tab.doc_id,
            doc: tab.doc,
            view: tab.state,
        }
    }
}

impl MapTab<'_> {
    pub fn z_levels(&self) -> i32 {
        self.doc.map().size().z
    }

    pub fn set_z(&mut self, z: i32) {
        self.view.z = z.clamp(1, self.z_levels());
    }

    pub fn set_tool(&mut self, tool: Tool) {
        self.view.tools.set_tool(self.doc, tool);
    }

    pub fn undo(&mut self) {
        self.view.tools.end_stroke(self.doc);
        self.doc.undo();
    }

    pub fn redo(&mut self) {
        self.view.tools.end_stroke(self.doc);
        self.doc.redo();
    }

    /// Copy, cut, paste, delete (on the selection, or else on `at` or the tile last hovered) and
    /// deselect.
    pub fn tile_action(
        &mut self,
        action: TileAction,
        at: Option<Coord3>,
        edit: &EditInput,
        env: &mut EnvState,
    ) -> TabOutput {
        let at = at.or_else(|| {
            self.view
                .last_hovered
                .map(|(x, y)| Coord3::new(x, y, self.view.z))
        });
        let mut output = TabOutput::default();
        let (visibility, defaults) = (edit.visibility, &env.defaults.clone());
        match action {
            TileAction::Copy => output.copied = self.view.tools.copy(self.doc, at, visibility),
            TileAction::Cut => match self.view.tools.cut(self.doc, at, visibility, defaults) {
                Ok((copied, _)) => output.copied = copied,
                Err(error) => output.error = edit_error::<()>(Err(error)),
            },
            TileAction::Paste => {
                if let (Some(clipboard), Some(at)) = (edit.clipboard, at) {
                    let result = self.view.tools.paste(self.doc, clipboard, at, defaults);
                    output.error = edit_error(result);
                    output.tool = Some(Tool::Select);
                }
            }
            TileAction::Delete => {
                let result = self
                    .view
                    .tools
                    .delete_tiles(self.doc, at, visibility, defaults);
                output.error = edit_error(result);
            }
            TileAction::Deselect => self.view.tools.deselect(self.doc),
            TileAction::Orient(orientation) => {
                let mut reorienter = env.reorienter();
                let tools = &mut self.view.tools;
                match tools.orient(
                    self.doc,
                    at,
                    orientation,
                    &mut reorienter,
                    visibility,
                    defaults,
                ) {
                    Ok(Some((_, report))) => self.set_turn_report(orientation, report),
                    Ok(None) => {
                        output.error = Some(
                            "The selection would leave the map: move it away from the edge first."
                                .to_owned(),
                        );
                    }
                    Err(error) => output.error = edit_error::<()>(Err(error)),
                }
            }
        }
        output
    }

    /// Rotates or flips the whole map (every atom, hidden ones too), as one undo step. The
    /// selection and focus go: their tiles moved.
    pub fn orient_map(&mut self, orientation: Orientation, env: &mut EnvState) -> Option<String> {
        self.view.tools.deselect(self.doc);
        self.clear_focus();
        let mut reorienter = env.reorienter();
        let (tx, report) = orient_map(self.doc.map(), orientation, &mut reorienter);
        let name = format!("{} Map", orientation.name());
        let error = edit_error(self.doc.apply(&name, tx));
        if error.is_none() {
            self.set_turn_report(orientation, report);
            self.view.needs_fit = true;
        }
        error
    }

    /// Keeps what a turn left to check, for the status bar; a turn with nothing clears it.
    fn set_turn_report(&mut self, orientation: Orientation, report: Report) {
        self.view.turn_report = (!report.is_empty()).then(|| TurnReport {
            name: orientation.name(),
            report,
            next: HashMap::new(),
        });
    }

    /// The status bar's list of what the last rotation or flip left to check: each message, with
    /// a button that shows its tiles in turn.
    fn turn_report_menu(&mut self, ui: &mut egui::Ui) {
        let Some(turn) = &self.view.turn_report else {
            return;
        };
        let atoms: usize = turn.report.check.values().map(Vec::len).sum();
        ui.separator();
        let mut show = None;
        let mut dismiss = false;
        ui.menu_button(format!("⚠ {atoms} to check"), |ui| {
            ui.label(format!(
                "After {}, these atoms may need fixing by hand:",
                turn.name.to_lowercase()
            ));
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(400.0)
                .show(ui, |ui| {
                    for (message, tiles) in &turn.report.check {
                        ui.horizontal(|ui| {
                            if ui
                                .small_button("Show")
                                .on_hover_text("Show the next of its tiles")
                                .clicked()
                            {
                                show = Some(message.clone());
                            }
                            ui.label(format!("{} × {message}", tiles.len()));
                        });
                    }
                });
            ui.separator();
            if ui.button("Dismiss").clicked() {
                dismiss = true;
                ui.close();
            }
        })
        .response
        .on_hover_text("What the last rotation or flip couldn't turn right");
        if dismiss {
            self.view.turn_report = None;
        }
        if let Some(message) = show
            && let Some(turn) = &mut self.view.turn_report
        {
            let tiles = &turn.report.check[&message];
            let next = turn.next.entry(message).or_default();
            let coord = tiles[*next % tiles.len()];
            *next += 1;
            self.focus(coord);
        }
    }

    /// Shows the tile: its z-level, centred in the view, flashing for a moment.
    pub fn focus(&mut self, coord: Coord3) {
        self.set_z(coord.z);
        let tile = view::tile_rect(coord.x, coord.y, self.doc.map().size());
        let center = Point::new(
            (tile.min.x + tile.max.x) / 2.0,
            (tile.min.y + tile.max.y) / 2.0,
        );
        self.view
            .camera
            .center_on(center, to_point(self.view.view_rect.size()));
        self.view.needs_fit = false;
        self.view.flash = Some((coord, Instant::now()));
    }

    /// Focuses on the selected tiles: everything else is dimmed, until [`clear_focus`]. The
    /// focus keeps these tiles when the selection changes.
    ///
    /// [`clear_focus`]: Self::clear_focus
    pub fn focus_on_selection(&mut self) {
        let tiles = self.view.tools.selection().clone();
        self.view
            .tools
            .set_focus((!tiles.is_empty()).then(|| tiles.clone()));
        self.view.focus_tiles = (!tiles.is_empty()).then(|| Focus {
            tiles,
            size: Coord3::new(0, 0, 0),
            outside: Vec::new(),
        });
    }

    pub fn clear_focus(&mut self) {
        self.view.tools.set_focus(None);
        self.view.focus_tiles = None;
    }

    pub fn has_focus(&self) -> bool {
        self.view.focus_tiles.is_some()
    }

    /// The tiles in focus, if there is a focus.
    pub fn focused_tiles(&self) -> Option<&Selection> {
        self.view.focus_tiles.as_ref().map(|focus| &focus.tiles)
    }

    /// Hides single atoms (the search panel's filter).
    pub fn set_atom_filter(&mut self, filter: &AtomFilter) {
        self.view.chunks.set_atom_filter(filter);
    }

    pub fn zoom_to(&mut self, step: i32) {
        let center = to_point(self.view.view_rect.size() / 2.0);
        self.view
            .camera
            .zoom_at(center, step - self.view.camera.step());
    }

    /// A picture of what the view shows of its z-level, or of the selected tiles (on theirs);
    /// with `options.levels`, also of the levels below.
    pub fn screenshot(
        &self,
        env: &mut EnvState,
        visibility: &Visibility,
        multi_z: bool,
        options: ShotOptions,
    ) -> Result<Picture, String> {
        let config = env.config.as_ref();
        let shot = Shot {
            z: self.view.z,
            levels: options.levels,
            multi_z,
            half: options.half,
            visibility,
            atom_filter: self.view.chunks.atom_filter(),
            tiles: options.selection.then(|| self.view.tools.selection()),
            blank: config.map_or(&[], |config| config.screenshot.blank.as_slice()),
            comments: config.and_then(|config| config.doc_comments.as_ref()),
        };
        screenshot::render(self.doc.map(), &shot, &env.env, &mut env.looks)
            .map_err(|error| format!("Screenshot: {error}"))
    }

    /// The number of selected tiles.
    pub fn selected(&self) -> usize {
        self.view.tools.selection().len()
    }

    /// True if the selection is of more than one tile, and `at` (the tile right-clicked, for the
    /// tile menu) is in it: what Focus on Selection and the selection's tools need.
    pub fn can_act_on_selection(&self, at: Option<Coord3>) -> bool {
        let selection = self.view.tools.selection();
        selection.len() > 1 && at.is_none_or(|at| selection.contains(at))
    }

    /// Shows the map view and its status bar in the rest of `ui`.
    pub fn show(&mut self, ui: &mut egui::Ui, env: &mut EnvState, edit: &EditInput) -> TabOutput {
        // The map may have lost z-levels since.
        self.set_z(self.view.z);
        // The dir of the picked atom, else of the prefab to place, if its icon state shows
        // several.
        let target = match edit.picked {
            Some(picked) => Some((picked, true)),
            None => edit.prefab.map(|prefab| (prefab, false)),
        };
        let dir = target.and_then(|(prefab, picked)| {
            let count = env.dir_count(prefab);
            (count > 1).then(|| DirShown {
                current: prefab_dir(&env.env, prefab),
                count,
                picked,
            })
        });
        let mut status = TabOutput::default();
        egui::Panel::bottom(("status", self.id)).show(ui, |ui| {
            status = self.status_bar(ui, edit.manip.is_some(), dir);
        });
        let mut output = egui::CentralPanel::no_frame()
            .show(ui, |ui| self.canvas(ui, env, edit))
            .inner;
        output.merge(status);
        output
    }

    /// `dir`: the prefab to place's dir, and how many its icon state shows, for the dir control.
    /// Its output: the mapmanip preview's Stop, and a dir to turn the prefab to.
    fn status_bar(&mut self, ui: &mut egui::Ui, manip: bool, dir: Option<DirShown>) -> TabOutput {
        let mut output = TabOutput::default();
        ui.horizontal(|ui| {
            if manip {
                ui.colored_label(MANIP_BORDER, "Mapmanip preview")
                    .on_hover_text(
                        "The map as its mapmanip config could leave it in game. It can't be edited \
                     while this is shown",
                    );
                if ui
                    .small_button("Stop")
                    .on_hover_text("Stop the preview, to edit the map again")
                    .clicked()
                {
                    output.stop_manip = true;
                }
                ui.separator();
            }
            let text = match self.view.hovered {
                Some((x, y)) => format!("X:{x:03} Y:{y:03}"),
                None => "out of bounds".to_owned(),
            };
            ui.monospace(text)
                .on_hover_text("Tile coordinates of the mouse");
            if let (Some((_, lighting)), Some((x, y))) = (&self.view.lighting, self.view.hovered)
                && let Some(light) = lighting.tile_light(Coord3::new(x, y, self.view.z))
            {
                ui.separator();
                let brightest = light.iter().copied().fold(0.0, f32::max);
                ui.monospace(format!("Light {:3.0}%", brightest * 100.0))
                    .on_hover_text(
                        "How lit the middle of the tile under the mouse is in game: its                          brightest colour channel, 0% being black",
                    );
            }
            if let Some((atom, _)) = &self.view.hovered_atom {
                ui.separator();
                ui.monospace(&atom.prefab.path)
                    .on_hover_text("The atom under the mouse");
            }
            let selected = self.view.tools.selection().len();
            if selected > 0 {
                ui.separator();
                ui.monospace(format!("{selected} selected"))
                    .on_hover_text("Selected tiles (Ctrl+D deselects)");
            }
            if let Some(focus) = &self.view.focus_tiles {
                ui.separator();
                if ui
                    .link(format!("{} in focus", focus.tiles.len()))
                    .on_hover_text("Tiles in focus; the rest is dimmed. Click to clear the focus")
                    .clicked()
                {
                    self.clear_focus();
                }
            }
            self.turn_report_menu(ui);
            ui.separator();
            ui.monospace(format!("{:.0}%", self.view.camera.zoom() * 100.0))
                .on_hover_text("Zoom (mouse wheel)");
            if self.view.building {
                ui.separator();
                ui.spinner();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.z_levels() > 1 {
                    self.z_controls(ui);
                }
                if let Some(dir) = dir {
                    if self.z_levels() > 1 {
                        ui.separator();
                    }
                    output.turn = self.dir_controls(ui, dir);
                } else {
                    self.view.dir_wheel = 0.0;
                }
            });
        });
        output
    }

    /// Arrows to step through the z-levels, and the one shown. Drawn right to left.
    fn z_controls(&mut self, ui: &mut egui::Ui) {
        let up = ui
            .add_enabled(self.view.z < self.z_levels(), egui::Button::new("⏶"))
            .on_hover_text("Next z-level (Ctrl+Up, or the wheel)");
        let down = ui
            .add_enabled(self.view.z > 1, egui::Button::new("⏷"))
            .on_hover_text("Previous z-level (Ctrl+Down, or the wheel)");
        let label = ui
            .monospace(format!("Z:{}", self.view.z))
            .on_hover_text("Current z-level (the wheel changes it)");
        if up.clicked() {
            self.set_z(self.view.z + 1);
        }
        if down.clicked() {
            self.set_z(self.view.z - 1);
        }
        let over = up.rect.union(down.rect).union(label.rect);
        let steps = wheel_steps(ui, over, &mut self.view.z_wheel);
        if steps != 0 {
            let z = (self.view.z + steps).clamp(1, self.z_levels());
            if z != self.view.z {
                self.set_z(z);
            }
        }
    }

    /// The dir of the picked atom or the prefab to place: a button for each cardinal, and the
    /// wheel turning it through all its icon state's dirs. Drawn right to left. Returns the dir
    /// chosen.
    fn dir_controls(&mut self, ui: &mut egui::Ui, dir: DirShown) -> Option<i32> {
        let DirShown {
            current,
            count,
            picked,
        } = dir;
        let what = if picked {
            "the picked atom"
        } else {
            "the prefab to place"
        };
        let mut chosen = None;
        // Right to left: shown as ← ↓ ↑ →.
        let mut over = egui::Rect::NOTHING;
        for (dir, arrow, name) in [
            (4, "→", "east"),
            (1, "↑", "north"),
            (2, "↓", "south"),
            (8, "←", "west"),
        ] {
            let button = egui::Button::new(arrow).selected(current == Some(dir));
            let response = ui
                .add(button)
                .on_hover_text(format!("Turn {what} {name} (or the wheel)"));
            over = over.union(response.rect);
            if response.clicked() {
                chosen = Some(dir);
            }
        }
        let text = current.map_or("?".to_owned(), dir_label);
        let label = ui.monospace(format!("Dir:{text}")).on_hover_text(format!(
            "The dir of {what} (the wheel turns it clockwise). Pick an atom to turn it"
        ));
        over = over.union(label.rect);
        let steps = wheel_steps(ui, over, &mut self.view.dir_wheel);
        if steps != 0 {
            let mut dir = current;
            for _ in 0..steps.unsigned_abs() {
                dir = Some(step_dir(dir, count, steps > 0));
            }
            chosen = dir;
        }
        chosen.filter(|&dir| Some(dir) != current)
    }

    fn canvas(&mut self, ui: &mut egui::Ui, env: &mut EnvState, edit: &EditInput) -> TabOutput {
        let (visibility, multi_z) = (edit.visibility, edit.multi_z);
        let rect = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(rect, Sense::click_and_drag());
        self.view.view_rect = rect;
        if self.view.needs_fit && rect.width() > 0.0 {
            self.view
                .camera
                .fit(to_point(rect.size()), self.doc.map().size());
            self.view.needs_fit = false;
        }
        self.handle_input(ui, &response, rect, edit.focused);
        self.sync_manip(edit.manip.as_ref());
        let prefab_dirs = edit.prefab.map_or(1, |prefab| env.dir_count(prefab));
        // The atom under the mouse, from the chunks as last drawn, so it is the one on screen.
        let shown_map = edit.manip.as_ref().map_or(self.doc.map(), |m| m.map);
        let shown_chunks = match &self.view.manip {
            Some(layer) => &layer.chunks,
            None => &self.view.chunks,
        };
        self.view.hovered_atom = self.view.hover_world.and_then(|world| {
            let hit = shown_chunks.atom_at(self.view.z, world, env.looks.sprites().atlas())?;
            let atom = AtomRef::at(shown_map, hit.coord, hit.index)?;
            Some((atom, hit.quad))
        });
        let mut output = self.run_tool(ui, &response, env, edit, prefab_dirs);
        if response.secondary_clicked() {
            self.view.tools.end_stroke(self.doc);
            self.view.menu_tile = self
                .view
                .hovered
                .map(|(x, y)| Coord3::new(x, y, self.view.z));
        }
        let quick_dragged = std::mem::take(&mut self.view.quick_drag);
        if self.view.menu_tile.is_some() {
            output.merge(self.tile_menu(&response, env, edit));
        }
        // A quick edit let go of while the menu closed: make it its undo step. Only this view's:
        // another view of the map may have a stroke in progress.
        if quick_dragged
            && !self.view.quick_drag
            && !self.view.tools.is_active()
            && self.doc.is_editing()
        {
            self.doc.commit();
        }

        let ctx = ui.ctx().clone();
        let view_size = to_point(rect.size());
        let visible = self.view.camera.visible_world(view_size);

        // Bring the chunks in view up to date, lower z-levels too if they're drawn.
        self.view.chunks.sync(self.doc);
        self.sync_lighting(env, edit.lighting && edit.manip.is_none(), multi_z);
        self.view.chunks.sync_looks(env.looks.generation());
        if let Some(layer) = &mut self.view.manip {
            layer.chunks.sync_looks(env.looks.generation());
        }
        let shown_map = edit.manip.as_ref().map_or(self.doc.map(), |m| m.map);
        let first_z = if multi_z { 1 } else { self.view.z };
        let start = Instant::now();
        let mut building = false;
        for z in first_z..=self.view.z {
            let budget = BUILD_BUDGET.saturating_sub(start.elapsed());
            let EnvState {
                env: environment,
                looks,
                ..
            } = env;
            let chunks = match &mut self.view.manip {
                Some(layer) => &mut layer.chunks,
                None => &mut self.view.chunks,
            };
            let result = chunks.update(
                shown_map,
                z,
                visible,
                visibility,
                budget,
                &mut |map, coord, prefab| looks.look_at(environment, map, coord, prefab),
            );
            building |= result.pending;
        }
        self.view.building = building;
        if building {
            ctx.request_repaint();
        }
        let mods = ui.input(read_mods);
        let preview = self
            .view
            .tools
            .preview(self.doc, self.tool_input(env, edit, mods, prefab_dirs));
        // Before the textures are synced: a prefab not drawn yet is packed into the atlas here.
        let ghost_look = preview
            .ghost_prefab
            .as_ref()
            .map(|prefab| env.looks.look(&env.env, prefab));
        let route_looks: Vec<(Coord3, view::Look)> = edit
            .routes
            .iter()
            .flat_map(|plan| &plan.pieces)
            .filter(|(coord, _)| coord.z == self.view.z)
            .map(|(coord, prefab)| (*coord, env.looks.look(&env.env, prefab)))
            .collect();
        let decal_looks = self.tile_looks(env, edit.decals, visibility);
        env.sync_textures(&ctx);
        self.update_comments(env, visibility);

        // Paint on a layer of our own, transformed from world to screen pixels.
        let transform = TSTransform::new(
            rect.min.to_vec2() + to_vec(self.view.camera.pan),
            self.view.camera.zoom(),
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

        self.view.quads_drawn = 0;
        let manip_map = edit.manip.as_ref().map(|manip| manip.map);
        if multi_z && self.view.z > 1 {
            for z in 1..self.view.z {
                self.paint_level(&painter, env, z, visible, true, manip_map);
            }
            painter.rect_filled(visible_rect, 0.0, MULTI_Z_SHADOW);
        }
        self.paint_level(&painter, env, self.view.z, visible, false, manip_map);
        self.paint_tiles(&painter, env, &decal_looks, visible);
        self.paint_comments(&painter);
        self.paint_focus(&painter);
        if let Some(manip) = edit.manip.as_ref().filter(|m| m.outlines) {
            self.paint_manip(&painter, manip);
        }

        // Map border and hovered tile, one screen pixel wide.
        let pixel = 1.0 / self.view.camera.zoom();
        let world = map_world_size(self.doc.map().size());
        painter.rect_stroke(
            Rect::from_min_size(Pos2::ZERO, Vec2::new(world.x, world.y)),
            0.0,
            Stroke::new(pixel, Color32::from_gray(90)),
            StrokeKind::Outside,
        );
        self.paint_preview(&painter, env, preview, pixel, ghost_look.as_ref(), visible);
        self.paint_routes(&painter, env, &edit.routes, &route_looks, pixel, visible);
        output
    }

    /// The looks of the shown atoms of `tiles` on this z-level, in drawing order.
    fn tile_looks(
        &self,
        env: &mut EnvState,
        tiles: &[(Coord3, Vec<Prefab>)],
        visibility: &Visibility,
    ) -> Vec<(Coord3, view::Look)> {
        let mut looks: Vec<(Coord3, view::Look)> = tiles
            .iter()
            .filter(|(coord, _)| coord.z == self.view.z)
            .flat_map(|(coord, prefabs)| prefabs.iter().map(move |prefab| (*coord, prefab)))
            .filter(|(_, prefab)| visibility.is_visible(&prefab.path))
            .map(|(coord, prefab)| {
                let look = env.looks.look_at(&env.env, self.doc.map(), coord, prefab);
                (coord, look)
            })
            .collect();
        looks.sort_by_key(|(_, look)| look.order);
        looks
    }

    /// Draws tiles anew over the map, to show them as an edit would leave them.
    fn paint_tiles(
        &self,
        painter: &egui::Painter,
        env: &EnvState,
        looks: &[(Coord3, view::Look)],
        visible: view::Rect,
    ) {
        let size = self.doc.map().size();
        let quads: Vec<view::Quad> = looks
            .iter()
            .flat_map(|(coord, look)| {
                view::ghost_quads(look, std::slice::from_ref(coord), size, visible)
            })
            .collect();
        for mesh in quad_meshes(env, &quads, |color| color) {
            painter.add(Shape::Mesh(mesh));
        }
    }

    fn tool_input<'a>(
        &'a self,
        env: &'a EnvState,
        edit: &EditInput<'a>,
        mods: ToolMods,
        prefab_dirs: u32,
    ) -> ToolInput<'a> {
        ToolInput {
            tile: self
                .view
                .hovered
                .map(|(x, y)| Coord3::new(x, y, self.view.z)),
            world: self.view.hover_world,
            atom: self.view.hovered_atom.as_ref().map(|(atom, _)| atom),
            prefab: edit.prefab,
            mods,
            aim: edit.aim,
            ellipse: edit.ellipse,
            prefab_dirs,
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
        prefab_dirs: u32,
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
            tile: self
                .view
                .hovered
                .map(|(x, y)| Coord3::new(x, y, self.view.z)),
            world: self.view.hover_world,
            atom: self.view.hovered_atom.as_ref().map(|(atom, _)| atom),
            prefab: edit.prefab,
            mods,
            aim: edit.aim,
            ellipse: edit.ellipse,
            prefab_dirs,
            visibility: edit.visibility,
            defaults: &env.defaults,
            env: Some(&env.env),
        };
        let result = if pressed && response.hovered() && !space {
            self.view.tools.press(self.doc, input)
        } else if self.view.tools.is_active() && down {
            self.view.tools.drag(self.doc, input)
        } else if self.view.tools.is_active() {
            self.view.tools.release(self.doc, input)
        } else {
            return TabOutput::default();
        };
        match result {
            Ok(result) => TabOutput {
                picked: result.picked,
                ..TabOutput::default()
            },
            Err(error) => {
                // A locked map would refuse every frame of the drag: once is enough.
                if self.doc.lock().is_some() {
                    self.view.tools.end_stroke(self.doc);
                }
                TabOutput {
                    error: Some(format!("Edit failed: {error}")),
                    ..TabOutput::default()
                }
            }
        }
    }

    /// Highlights what the tool will change: tile overlays, the selected prefab's ghost where Add
    /// or Fill would place it, and the hovered atom tinted and outlined.
    #[allow(clippy::too_many_arguments)]
    fn paint_preview(
        &self,
        painter: &egui::Painter,
        env: &EnvState,
        preview: Preview,
        pixel: f32,
        ghost_look: Option<&view::Look>,
        visible: view::Rect,
    ) {
        let size = self.doc.map().size();
        let tile_rect = |c: Coord3| to_rect(view::tile_rect(c.x, c.y, size));
        let selection = self.view.tools.selection();
        if selection.z() == Some(self.view.z) {
            for (y, x0, x1) in selection.runs() {
                let rect = tile_rect(Coord3::new(x0, y, self.view.z))
                    .union(tile_rect(Coord3::new(x1, y, self.view.z)));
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
            if coord.z != self.view.z {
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
        if let Some((coord, start)) = self.view.flash
            && coord.z == self.view.z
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
        if let (Some(mark), Some((_, quad))) = (preview.atom, &self.view.hovered_atom) {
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

    /// Shows what routing would do: see-through copies of its pipes and cables, and an outline
    /// around what it is to connect, with an arrow out of the side to be connected.
    fn paint_routes(
        &self,
        painter: &egui::Painter,
        env: &EnvState,
        plans: &[&Plan],
        pieces: &[(Coord3, view::Look)],
        pixel: f32,
        visible: view::Rect,
    ) {
        let size = self.doc.map().size();
        for (coord, look) in pieces {
            let quads = view::ghost_quads(look, std::slice::from_ref(coord), size, visible);
            for mesh in quad_meshes(env, &quads, |color| color.gamma_multiply(ROUTE_OPACITY)) {
                painter.add(Shape::Mesh(mesh));
            }
        }
        for plan in plans {
            for target in plan.targets.iter().filter(|t| t.coord.z == self.view.z) {
                let failed = plan
                    .outcome
                    .unresolved
                    .iter()
                    .any(|left| left.coord == target.coord && left.path == target.path);
                let color = if failed { ROUTE_FAILED } else { ROUTE_TARGET };
                let rect = to_rect(view::tile_rect(target.coord.x, target.coord.y, size));
                let stroke = Stroke::new(2.0 * pixel, color);
                painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
                if let Some(front) = target.front() {
                    // World pixels run downwards.
                    let towards = Vec2::new(
                        (front.x - target.coord.x) as f32,
                        (target.coord.y - front.y) as f32,
                    );
                    painter.arrow(rect.center(), towards * rect.width() * 0.8, stroke);
                }
            }
        }
    }

    /// Dims what is outside the focus: on its z-level the tiles outside it, on others all of it.
    fn paint_focus(&mut self, painter: &egui::Painter) {
        let size = self.doc.map().size();
        let Some(focus) = &mut self.view.focus_tiles else {
            return;
        };
        let world = map_world_size(size);
        if focus.tiles.z() != Some(self.view.z) {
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

    /// Keeps the lighting up to date with the map, for the z-levels drawn, while `on`; drops it
    /// otherwise, or when the environment has no lighting rules.
    fn sync_lighting(&mut self, env: &EnvState, on: bool, multi_z: bool) {
        let config = env.config.as_ref();
        let rules = config.and_then(|config| config.lighting.as_ref());
        let (true, Some(rules), Some(config)) = (on, rules, config) else {
            self.view.lighting = None;
            return;
        };
        if self
            .view
            .lighting
            .as_ref()
            .is_none_or(|(id, _)| *id != env.id)
        {
            let lighting = Lighting::new(rules.clone(), config.pixel_offsets.clone());
            self.view.lighting = Some((env.id, lighting));
        }
        let (_, lighting) = self.view.lighting.as_mut().expect("set above");
        lighting.sync(&env.env, self.doc);
        let first_z = if multi_z { 1 } else { self.view.z };
        for z in first_z..=self.view.z {
            lighting.prepare(&env.env, self.doc.map(), z);
        }
    }

    /// Keeps the mapmanip preview's chunks to what `manip` shows (dropped when it shows nothing).
    fn sync_manip(&mut self, manip: Option<&ManipShown>) {
        let Some(manip) = manip else {
            self.view.manip = None;
            return;
        };
        match &mut self.view.manip {
            Some(layer) if layer.chunks.size() == manip.map.size() => {
                if layer.generation != manip.generation {
                    // Old quads stay until rebuilt, so the view doesn't flash empty.
                    layer.chunks.invalidate_all();
                    layer.generation = manip.generation;
                }
            }
            _ => {
                self.view.manip = Some(ManipLayer {
                    generation: manip.generation,
                    chunks: ChunkCache::new(manip.map.size()),
                    meshes: HashMap::new(),
                });
            }
        }
    }

    /// Outlines the submaps a mapmanip preview inserted, with their labels.
    fn paint_manip(&self, painter: &egui::Painter, manip: &ManipShown) {
        let size = manip.map.size();
        let pixel = 1.0 / self.view.camera.zoom();
        let stroke = Stroke::new(MANIP_WIDTH * pixel, MANIP_BORDER);
        let font = egui::FontId::proportional(MANIP_TEXT * pixel);
        for (a, b, label) in manip.regions {
            if !(a.z..=b.z).contains(&self.view.z) {
                continue;
            }
            let rect = to_rect(view::tile_rect(a.x, a.y, size))
                .union(to_rect(view::tile_rect(b.x, b.y, size)));
            painter.rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
            let at = rect.left_top() + Vec2::splat(4.0 * pixel);
            let galley = painter.layout_no_wrap(label.clone(), font.clone(), Color32::BLACK);
            let back = Rect::from_min_size(at, galley.size()).expand(2.0 * pixel);
            painter.rect_filled(back, 0.0, MANIP_BORDER);
            painter.galley(at, galley, Color32::BLACK);
        }
    }

    /// Draws z-level `z`. One `below` the level on show (multi-Z) leaves out its map comments.
    /// `manip_map`: the mapmanip preview's map, drawn in place of the map's own.
    fn paint_level(
        &mut self,
        painter: &egui::Painter,
        env: &EnvState,
        z: i32,
        visible: view::Rect,
        below: bool,
        manip_map: Option<&GridMap>,
    ) {
        let comments = env.config.as_ref().and_then(|c| c.doc_comments.as_ref());
        let below = comments
            .filter(|_| below)
            .map(|config| (manip_map.unwrap_or(self.doc.map()), config));
        let (chunks, meshes, lighting) = match &mut self.view.manip {
            Some(layer) => (&layer.chunks, &mut layer.meshes, None),
            None => (
                &self.view.chunks,
                &mut self.view.meshes,
                self.view.lighting.as_ref().map(|(_, lighting)| lighting),
            ),
        };
        let mut painted: OrderedMeshes = Vec::new();
        for (id, chunk) in chunks.visible(z, visible) {
            let light = lighting.map_or(0, |lighting| lighting.version(id));
            let entry = meshes.entry(id).or_insert(ChunkMeshes {
                version: 0,
                light: 0,
                meshes: Vec::new(),
                below: None,
            });
            let lit = lighting
                .filter(|_| light != 0)
                .map(|lighting| (lighting, z));
            if entry.version != chunk.version || entry.light != light {
                *entry = ChunkMeshes {
                    version: chunk.version,
                    light,
                    meshes: chunk_meshes(env, &chunk.quads, lit),
                    below: None,
                };
            }
            let mut shown = &entry.meshes;
            if let Some((map, config)) = below {
                let without = entry.below.get_or_insert_with(|| {
                    without_comments(map, z, config, &chunk.quads)
                        .map(|quads| chunk_meshes(env, &quads, lit))
                });
                if let Some(without) = without {
                    shown = without;
                }
            }
            painted.extend_from_slice(shown);
            self.view.quads_drawn += chunk.quads.len();
        }
        // Sprites reach into neighbouring chunks, so draw order must hold across them. Stable:
        // ties keep the chunks' order.
        painted.sort_by_key(|(order, _)| *order);
        painter.extend(painted.into_iter().map(|(_, mesh)| Shape::Mesh(mesh)));
    }

    fn handle_input(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        rect: Rect,
        focused: bool,
    ) {
        // Typing in a text box (a var's value, a filter) ends when the mouse comes onto the map
        // or presses any button on it, taking what was typed: then middle-drag panning, Space
        // and the tool hotkeys go to the map instead of into the box.
        let inside = response.contains_pointer();
        let pressed = inside && ui.input(|i| i.pointer.any_pressed());
        if (inside && !self.view.pointer_inside || pressed) && ui.ctx().egui_wants_keyboard_input()
        {
            ui.ctx().memory_mut(|memory| memory.stop_text_input());
        }
        self.view.pointer_inside = inside;
        // Middle drag pans; so does moving the mouse over the map with Space held (no click
        // needed), unless Space is being typed into a text box.
        let space = ui.input(|i| i.key_down(Key::Space)) && !ui.ctx().egui_wants_keyboard_input();
        if response.dragged_by(PointerButton::Middle) {
            self.view.camera.pan_by(to_point(response.drag_delta()));
        } else if space && (response.contains_pointer() || response.dragged()) {
            self.view
                .camera
                .pan_by(to_point(ui.input(|i| i.pointer.delta())));
        }

        self.view.hovered = None;
        self.view.hover_world = None;
        if let Some(pointer) = response.hover_pos() {
            let local = to_point(pointer - rect.min);
            let wheel = wheel_points(ui);
            self.view.wheel += wheel;
            let steps = (self.view.wheel / POINTS_PER_NOTCH).trunc();
            if steps != 0.0 {
                self.view.wheel -= steps * POINTS_PER_NOTCH;
                self.view.camera.zoom_at(local, steps as i32);
            }
            let world = self.view.camera.screen_to_world(local);
            self.view.hover_world = Some(world);
            self.view.hovered = tile_at(world, self.doc.map().size());
            if self.view.hovered.is_some() {
                self.view.last_hovered = self.view.hovered;
            }
        } else {
            self.view.wheel = 0.0;
        }

        if focused && !ui.ctx().egui_wants_keyboard_input() {
            let next = KeyboardShortcut::new(Modifiers::COMMAND, Key::ArrowUp);
            let previous = KeyboardShortcut::new(Modifiers::COMMAND, Key::ArrowDown);
            if ui.input_mut(|i| i.consume_shortcut(&next)) {
                self.set_z(self.view.z + 1);
            }
            if ui.input_mut(|i| i.consume_shortcut(&previous)) {
                self.set_z(self.view.z - 1);
            }
        }
    }
}

/// Meshes for a chunk's quads, in order; consecutive quads of the same draw order and atlas page
/// share one.
/// With `lit` (the lighting, and the z-level), each corner of a quad is multiplied by the light
/// there, unless the quad's plane is drawn over the darkness.
fn chunk_meshes(
    env: &EnvState,
    quads: &[view::Quad],
    lit: Option<(&Lighting, i32)>,
) -> OrderedMeshes {
    quads
        .chunk_by(|a, b| a.order == b.order)
        .flat_map(|run| {
            let meshes = match lit {
                Some((lighting, z)) => lit_meshes(env, run, lighting, z),
                None => quad_meshes(env, run, |color| color),
            };
            meshes.into_iter().map(|mesh| (run[0].order, mesh))
        })
        .collect()
}

/// Meshes for quads on z-level `z`, lit.
fn lit_meshes(env: &EnvState, quads: &[view::Quad], lighting: &Lighting, z: i32) -> Vec<Arc<Mesh>> {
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
        let rect = to_rect(quad.rect);
        mesh.add_rect_with_uv(
            rect,
            Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)),
            Color32::from_rgba_unmultiplied(r, g, b, a),
        );
        if quad.order.plane >= lighting.plane() {
            continue;
        }
        // add_rect_with_uv's vertices: left top, right top, left bottom, right bottom.
        let corners = [
            rect.left_top(),
            rect.right_top(),
            rect.left_bottom(),
            rect.right_bottom(),
        ];
        let first = mesh.vertices.len() - 4;
        for (vertex, corner) in mesh.vertices[first..].iter_mut().zip(corners) {
            let Some(light) = lighting.light_at(z, quad.tile, to_point(corner.to_vec2())) else {
                continue;
            };
            let channel = |c: u8, l: f32| (c as f32 * l).round() as u8;
            vertex.color = Color32::from_rgba_unmultiplied(
                channel(r, light[0]),
                channel(g, light[1]),
                channel(b, light[2]),
                a,
            );
        }
    }
    meshes.into_iter().map(Arc::new).collect()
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

/// Whole wheel notches turned with the mouse over `rect`, up positive, keeping the rest in
/// `wheel`. `hover_pos` rather than `hovered`, as a disabled button isn't hovered.
fn wheel_steps(ui: &egui::Ui, rect: Rect, wheel: &mut f32) -> i32 {
    let over = ui
        .input(|i| i.pointer.hover_pos())
        .is_some_and(|pos| rect.contains(pos));
    if !over {
        *wheel = 0.0;
        return 0;
    }
    *wheel += wheel_points(ui);
    let steps = (*wheel / POINTS_PER_NOTCH).trunc();
    *wheel -= steps * POINTS_PER_NOTCH;
    steps as i32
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
