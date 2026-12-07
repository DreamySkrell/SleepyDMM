//! Map tools, as StrongDMM's (`wsmap/tools/`): the UI reports mouse presses, drags and releases
//! on tiles, and the tool edits the [`Document`].
//!
//! A stroke (press, drag, release) is one undo step. Tools that edit while dragging (Add, Delete
//! with Alt) use [`Document::begin`]/[`edit`](Document::edit)/[`commit`](Document::commit), so the
//! map changes under the mouse; Fill edits on release. Alt and Ctrl are read when each tile is
//! edited, as StrongDMM reads them every frame.
//!
//! The Select tool keeps a [`Selection`]. Dragging inside it moves what is visible on its tiles,
//! and the selection "floats": it remembers what was under it, which comes back as it moves on,
//! until a new selection is made or the map is changed some other way. Pasting makes a floating
//! selection of the pasted tiles. Copy, cut and delete act on the selection, or on the hovered
//! tile when there is none.
//!
//! With a focus ([`ToolState::set_focus`]) the tools change only tiles in it: what would land
//! outside (a paste, a moved selection, a fill) is dropped there, and an atom isn't moved out.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use sleepydmm_env::Environment;
use sleepydmm_map::{
    AtomKind, Changes, Constant, Coord3, EditError, GridMap, Op, Prefab, Transaction, atom_kind,
};

use crate::Document;
use crate::clipboard::{Clipboard, delete_tiles};
use crate::orient::{Orientation, Pivot, Reorienter, Report, turn_tiles};
use crate::selection::{FloodBy, Selection, area_of, flood_region};
use crate::shapes::Ellipse;
use crate::tile_edit::{
    TileDefaults, add_prefab, clear_visible, int_var, place_atom, remove_atom, replace_atom,
    replace_visible, set_var, type_default, visible_atoms,
};
use crate::view::{Point, TILE_SIZE, Visibility};

/// StrongDMM's seven map tools, and ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Add,
    Fill,
    Select,
    Move,
    Pick,
    Delete,
    Replace,
    FloodFill,
    Circle,
}

impl Tool {
    pub const ALL: [Tool; 9] = [
        Tool::Add,
        Tool::Fill,
        Tool::Select,
        Tool::Move,
        Tool::Pick,
        Tool::Delete,
        Tool::Replace,
        Tool::FloodFill,
        Tool::Circle,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Add => "Add",
            Tool::Fill => "Fill",
            Tool::Select => "Select",
            Tool::Move => "Move",
            Tool::Pick => "Pick",
            Tool::Delete => "Delete",
            Tool::Replace => "Replace",
            Tool::FloodFill => "Flood Fill",
            Tool::Circle => "Circle",
        }
    }

    /// What the tool does and how Alt and Ctrl change it, for tooltips.
    pub fn help(self) -> &'static str {
        match self {
            Tool::Add => {
                "Place the selected prefab: objs on top, a turf or area replaces the old one.\n\
                 Hold Alt: an obj replaces every obj, a turf or area is stacked.\n\
                 Hold Shift: place one obj or mob where the mouse is, by pixels (pixel_x, pixel_y).\n\
                 Hold Ctrl (or turn on Aim Dir): the mouse's place in the tile picks the dir."
            }
            Tool::Fill => {
                "Drag a rectangle to fill it with the selected prefab, placed as by Add.\n\
                 Hold Alt: place as Add with Alt. Hold Ctrl: fill only the border."
            }
            Tool::Select => {
                "Drag a rectangle to select tiles. Drag inside the selection to move what is \
                 visible on them; what they cover comes back as they move on.\n\
                 Hold Shift: add the rectangle to the selection. Hold Ctrl: take it out.\n\
                 Right-click a tile to select its room or area.\n\
                 Ctrl+C, Ctrl+X, Ctrl+V: copy, cut, paste. Delete: delete. Ctrl+D: deselect."
            }
            Tool::Move => {
                "Drag an atom to another tile.\n\
                 Hold Shift while dragging to nudge it by pixels (pixel_x, pixel_y)."
            }
            Tool::Pick => {
                "Select the atom under the mouse.\n\
                 Hold S to pick with any tool; releasing it goes back to that tool."
            }
            Tool::Delete => {
                "Delete the atom under the mouse.\n\
                 Hold D to delete with any tool; releasing it goes back to that tool.\n\
                 Hold Alt: drag to delete every visible atom on the tiles."
            }
            Tool::Replace => "Replace the atom under the mouse with the selected prefab.",
            Tool::FloodFill => {
                "Click a tile to place the selected prefab, as by Add, on it and every tile \
                 joined to it with the same turfs (the same area while areas are shown).\n\
                 Stops at the edge of the selection (made with Select before) and the focus.\n\
                 Hold Alt: place as Add with Alt."
            }
            Tool::Circle => {
                "Click to place the selected prefab, as by Add, on an ellipse centred on the \
                 tile: its width, height and band (0: filled) are beside the tools.\n\
                 Hold Alt: place as Add with Alt."
            }
        }
    }
}

/// The tool in use: the one chosen, or one used only while its key is held (S holds Pick), after
/// which the chosen tool is back. So a mapper can hold S, pick an atom, release S and place it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolChoice {
    chosen: Tool,
    held: Option<Tool>,
}

impl ToolChoice {
    pub fn new(tool: Tool) -> ToolChoice {
        ToolChoice {
            chosen: tool,
            held: None,
        }
    }

    pub fn current(&self) -> Tool {
        self.held.unwrap_or(self.chosen)
    }

    /// The tool chosen for good, which a hold falls back to.
    pub fn chosen(&self) -> Tool {
        self.chosen
    }

    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// The tool used while its key is held, if any.
    pub fn held(&self) -> Option<Tool> {
        self.held
    }

    /// Switches to `tool` for good, ending any hold.
    pub fn choose(&mut self, tool: Tool) {
        self.chosen = tool;
        self.held = None;
    }

    /// Uses `tool` until [`release`](Self::release). While a hold lasts, more holds (key repeats)
    /// change nothing.
    pub fn hold(&mut self, tool: Tool) {
        if self.held.is_none() {
            self.held = Some(tool);
        }
    }

    /// The held key is up: back to the chosen tool.
    pub fn release(&mut self) {
        self.held = None;
    }
}

/// Modifier keys held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolMods {
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
}

/// One atom of a map: its tile, its index in the tile's prefabs, and the prefab it was, so a
/// reference made stale by an edit can be told apart.
#[derive(Debug, Clone, PartialEq)]
pub struct AtomRef {
    pub coord: Coord3,
    pub index: usize,
    pub prefab: Prefab,
}

impl AtomRef {
    /// The atom at `index` on the tile at `coord`, if there is one.
    pub fn at(map: &GridMap, coord: Coord3, index: usize) -> Option<AtomRef> {
        let prefab = map.grid().get(coord)?.prefabs.get(index)?.clone();
        Some(AtomRef {
            coord,
            index,
            prefab,
        })
    }

    /// True if the map still has this prefab at this place.
    pub fn is_current(&self, map: &GridMap) -> bool {
        map.grid()
            .get(self.coord)
            .and_then(|tile| tile.prefabs.get(self.index))
            == Some(&self.prefab)
    }

    /// This atom on the map now: itself if it is current, else the one copy of its prefab left
    /// on its tile (another edit moved it within the tile). `None` if there is none, or several.
    pub fn find_again(&self, map: &GridMap) -> Option<AtomRef> {
        if self.is_current(map) {
            return Some(self.clone());
        }
        let prefabs = &map.grid().get(self.coord)?.prefabs;
        let mut copies = prefabs
            .iter()
            .enumerate()
            .filter(|(_, p)| **p == self.prefab);
        let (index, _) = copies.next()?;
        if copies.next().is_some() {
            return None;
        }
        Some(AtomRef {
            index,
            ..self.clone()
        })
    }
}

/// What a tool sees at a moment: the mouse, the keys and the editor state it uses.
#[derive(Clone, Copy)]
pub struct ToolInput<'a> {
    /// The tile under the mouse on the current z-level, `None` outside the map.
    pub tile: Option<Coord3>,
    /// The mouse position in world pixels (y downwards), `None` outside the map view.
    pub world: Option<Point>,
    /// The atom under the mouse.
    pub atom: Option<&'a AtomRef>,
    /// The prefab Add, Fill and Replace place.
    pub prefab: Option<&'a Prefab>,
    pub mods: ToolMods,
    /// Add picks the `dir` by the mouse's place in the tile (the toolbar's toggle; Ctrl does
    /// the same while held).
    pub aim: bool,
    /// How many dirs (1, 4 or 8) the icon state of `prefab` has.
    pub prefab_dirs: u32,
    /// The ellipse the Circle tool places.
    pub ellipse: Ellipse,
    pub visibility: &'a Visibility,
    pub defaults: &'a TileDefaults,
    /// The codebase, for type defaults: a var set to its type's default is removed.
    pub env: Option<&'a Environment>,
}

/// What a tool call did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolResult {
    /// Tiles changed, to redraw.
    pub changes: Changes,
    /// The atom Pick (or Move) picked.
    pub picked: Option<AtomRef>,
}

/// How a tile or atom is highlighted, as StrongDMM's overlay colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// White.
    Normal,
    /// With Alt held: gold.
    Alt,
    /// Deleting: red.
    Erase,
    /// Picking or replacing: green.
    Pick,
}

/// What to highlight on the map for the current tool.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    /// Single tiles (tiles edited by this stroke, or the hovered tile).
    pub tiles: Vec<(Coord3, Mark)>,
    /// A rectangle of tiles, corners included (Fill while dragging).
    pub area: Option<(Coord3, Coord3, Mark)>,
    /// The hovered atom.
    pub atom: Option<Mark>,
    /// Tiles to draw a see-through copy of the selected prefab on, where Add or Fill would place
    /// it: the hovered tile, or Fill's rectangle (its border with Ctrl) while dragging. Empty if
    /// its type is hidden, since it wouldn't show once placed either.
    pub ghost: Vec<Coord3>,
    /// Pixels (x right, y up) the ghost is moved by on top of its own offset: Add with Shift.
    pub ghost_offset: [i32; 2],
    /// What the ghost shows: the selected prefab, turned as Add would place it when aiming.
    pub ghost_prefab: Option<Prefab>,
}

/// A stroke in progress.
#[derive(Debug, Clone)]
enum Stroke {
    /// Add.
    Add {
        /// Tiles placed on so far, each once per stroke (StrongDMM's `editedTiles`).
        done: HashSet<Coord3>,
        /// The dir aimed at when the button went down, which every tile of the stroke gets:
        /// a drag enters tiles at their edges, so it couldn't aim on each.
        dir: Option<i32>,
    },
    /// Fill: the rectangle's corners.
    Fill { start: Coord3, end: Coord3 },
    /// Delete with Alt: tiles cleared so far.
    Clear(HashSet<Coord3>),
    /// Select: dragging out a rectangle from `start`, which with `adjust` is added to or taken
    /// out of the selection as it was at the press.
    Select {
        start: Coord3,
        adjust: Option<(Adjust, Selection)>,
    },
    /// Select: dragging the selection.
    MoveArea(Box<AreaMove>),
    /// Move: dragging an atom.
    Move(Box<AtomMove>),
}

/// How a Select drag with Shift or Ctrl changes the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Adjust {
    /// Shift: adds the rectangle.
    Add,
    /// Ctrl: takes the rectangle out.
    Remove,
}

/// Moving the selection's contents. Each drag works out the whole move from the map as it was
/// when the button went down, so moving back puts everything back.
#[derive(Debug, Clone)]
struct AreaMove {
    start: Coord3,
    /// The current offset from where the selection was.
    offset: (i32, i32),
    /// The selection when the button went down.
    from: Selection,
    /// What moves: the visible atoms of each selected tile.
    content: Vec<(Coord3, Vec<Prefab>)>,
    /// What each selected tile is left with when its contents move away: its hidden atoms plus
    /// the visible ones of what the floating selection covered (cleared if it isn't floating).
    base: HashMap<Coord3, Vec<Prefab>>,
    /// Each tile this drag has changed, as it was when the button went down.
    original: HashMap<Coord3, Vec<Prefab>>,
    visibility: Visibility,
    defaults: TileDefaults,
    /// The floating state when the button went down, if it was valid.
    floating: Option<Floating>,
}

/// Dragging one atom with the Move tool.
#[derive(Debug, Clone)]
struct AtomMove {
    atom: AtomRef,
    /// While Shift is held: the mouse position and the atom's `pixel_x`, `pixel_y` when it went
    /// down.
    nudge: Option<(Point, i32, i32)>,
}

/// What a floating selection covers.
#[derive(Debug, Clone)]
struct Floating {
    /// What each selected tile held before the selection's contents landed on it.
    under: HashMap<Coord3, Vec<Prefab>>,
    /// The document revision this is valid for: any other change to the map ends it.
    revision: u64,
    /// What it turns about, once it has been turned: kept so turning back puts it back.
    pivot: Option<Pivot>,
}

/// The selected tool, its stroke in progress, and the selection.
#[derive(Debug, Clone)]
pub struct ToolState {
    tool: Tool,
    stroke: Option<Stroke>,
    selection: Selection,
    floating: Option<Floating>,
    /// The tiles edits are kept to, if there is a focus.
    focus: Option<Selection>,
    /// The Flood Fill tool's last region, for its preview while the mouse stays on a tile.
    flood_cache: RefCell<Option<(FloodKey, Vec<Coord3>)>>,
}

/// What a flood fill region depends on, to know when it must be worked out again.
#[derive(Debug, Clone, PartialEq)]
struct FloodKey {
    start: Coord3,
    revision: u64,
    by: FloodBy,
    selection: Selection,
    focus: Option<Selection>,
}

impl Default for ToolState {
    fn default() -> ToolState {
        ToolState::new(Tool::Add)
    }
}

impl ToolState {
    pub fn new(tool: Tool) -> ToolState {
        ToolState {
            tool,
            stroke: None,
            selection: Selection::new(),
            floating: None,
            focus: None,
            flood_cache: RefCell::new(None),
        }
    }

    /// Keeps edits to `focus` (all tiles when `None`).
    pub fn set_focus(&mut self, focus: Option<Selection>) {
        self.focus = focus;
    }

    /// The tiles edits are kept to, if there is a focus.
    pub fn focus(&self) -> Option<&Selection> {
        self.focus.as_ref()
    }

    /// True if the tools may change the tile at `coord`.
    pub fn may_edit(&self, coord: Coord3) -> bool {
        may_edit(self.focus.as_ref(), coord)
    }

    /// `tx` without its changes to tiles outside the focus.
    fn restrict(&self, tx: Transaction) -> Transaction {
        restrict(self.focus.as_ref(), tx)
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// True while a stroke is in progress.
    pub fn is_active(&self) -> bool {
        self.stroke.is_some()
    }

    /// Switches tool. A stroke in progress is finished: what it already changed stays, as one
    /// undo step; a Fill not yet released is dropped. Leaving the Select tool deselects, as in
    /// StrongDMM, except for Flood Fill, which stays within the selection (and back).
    pub fn set_tool(&mut self, doc: &mut Document, tool: Tool) {
        if tool != self.tool {
            self.end_stroke(doc);
            let keep = matches!(
                (self.tool, tool),
                (Tool::Select, Tool::FloodFill) | (Tool::FloodFill, Tool::Select)
            );
            self.tool = tool;
            if !keep {
                self.selection = Selection::new();
            }
            self.floating = None;
        }
    }

    /// Ends a stroke without finishing it (the mouse left, the tab changed): what it changed
    /// stays as one undo step.
    pub fn end_stroke(&mut self, doc: &mut Document) {
        match self.stroke.take() {
            Some(Stroke::MoveArea(area)) => self.finish_area_move(doc, *area),
            Some(_) => {
                doc.commit();
            }
            None => {}
        }
    }

    /// The selected tiles (empty unless the Select or Flood Fill tool is in use).
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// Clears the selection.
    pub fn deselect(&mut self, doc: &mut Document) {
        self.end_stroke(doc);
        self.selection = Selection::new();
        self.floating = None;
    }

    /// The tiles copy, cut and delete act on: the selection, or else the hovered tile.
    pub fn target_tiles(&self, hovered: Option<Coord3>) -> Vec<Coord3> {
        if self.tool == Tool::Select && !self.selection.is_empty() {
            self.selection.tiles().collect()
        } else {
            hovered.into_iter().collect()
        }
    }

    /// Copies the visible atoms of the target tiles.
    pub fn copy(
        &self,
        doc: &Document,
        hovered: Option<Coord3>,
        visibility: &Visibility,
    ) -> Option<Clipboard> {
        Clipboard::copy(doc.map(), &self.target_tiles(hovered), visibility)
    }

    /// Deletes the visible atoms of the target tiles, as one undo step.
    pub fn delete_tiles(
        &mut self,
        doc: &mut Document,
        hovered: Option<Coord3>,
        visibility: &Visibility,
        defaults: &TileDefaults,
    ) -> Result<Changes, EditError> {
        self.end_stroke(doc);
        let tx = delete_tiles(doc.map(), &self.target_tiles(hovered), visibility, defaults);
        doc.apply("Delete Tiles", self.restrict(tx))
    }

    /// Copies, then deletes, the target tiles.
    pub fn cut(
        &mut self,
        doc: &mut Document,
        hovered: Option<Coord3>,
        visibility: &Visibility,
        defaults: &TileDefaults,
    ) -> Result<(Option<Clipboard>, Changes), EditError> {
        self.end_stroke(doc);
        // Only what the cut deletes is copied.
        let tiles: Vec<Coord3> = (self.target_tiles(hovered).into_iter())
            .filter(|&c| self.may_edit(c))
            .collect();
        let clip = Clipboard::copy(doc.map(), &tiles, visibility);
        let tx = delete_tiles(doc.map(), &tiles, visibility, defaults);
        Ok((clip, doc.apply("Cut Tiles", tx)?))
    }

    /// Switches to the Select tool and selects `selection` (Select Room, Select Area).
    pub fn select(&mut self, doc: &mut Document, selection: Selection) {
        self.set_tool(doc, Tool::Select);
        self.deselect(doc);
        self.selection = selection;
    }

    /// Pastes with the clipboard's bottom-left tile at `at`, then selects the pasted tiles with
    /// the Select tool. The selection floats: moving it away brings back what was pasted over.
    pub fn paste(
        &mut self,
        doc: &mut Document,
        clipboard: &Clipboard,
        at: Coord3,
        defaults: &TileDefaults,
    ) -> Result<Changes, EditError> {
        self.set_tool(doc, Tool::Select);
        self.deselect(doc);
        let mut paste = clipboard.paste(doc.map(), at, defaults);
        paste.tiles.retain(|&c| self.may_edit(c));
        paste.under.retain(|&c, _| self.may_edit(c));
        if paste.tiles.is_empty() {
            return Ok(Changes::default());
        }
        let changes = doc.apply("Paste Tiles", self.restrict(paste.transaction))?;
        self.selection = Selection::from_tiles(paste.tiles);
        self.floating = Some(Floating {
            under: paste.under,
            revision: doc.revision(),
            pivot: None,
        });
        Ok(changes)
    }

    /// Turns or flips the selection (with the Select tool) as [`orient_selection`] does, or else
    /// the visible atoms of the hovered tile, in place. One undo step; `None` (and nothing
    /// changes) if the selection would leave the map.
    ///
    /// [`orient_selection`]: Self::orient_selection
    pub fn orient(
        &mut self,
        doc: &mut Document,
        hovered: Option<Coord3>,
        orientation: Orientation,
        reorienter: &mut Reorienter,
        visibility: &Visibility,
        defaults: &TileDefaults,
    ) -> Result<Option<(Changes, Report)>, EditError> {
        if self.tool == Tool::Select && !self.selection.is_empty() {
            return self.orient_selection(doc, orientation, reorienter, visibility, defaults);
        }
        self.end_stroke(doc);
        let mut report = Report::default();
        let Some(tile) = hovered.filter(|&c| self.may_edit(c) && doc.map().grid().contains(c))
        else {
            return Ok(Some((Changes::default(), report)));
        };
        let prefabs: Vec<Prefab> = (tile_prefabs(doc, tile).iter())
            .map(|p| match visibility.is_visible(&p.path) {
                true => reorienter.atom(p, orientation),
                false => p.clone(),
            })
            .collect();
        report.add(reorienter, tile);
        let changes = doc.apply(orientation.name(), one_tile(tile, prefabs))?;
        Ok(Some((changes, report)))
    }

    /// Turns or flips the selection's contents (what is visible on its tiles) within its bounding
    /// box, about the box's centre, as one undo step. Atoms turn by `reorienter`. The selection
    /// takes its new shape and floats, as after a move: what it covered comes back, and what it
    /// lands on is kept under it. `None` (and nothing changes) if it would leave the map.
    pub fn orient_selection(
        &mut self,
        doc: &mut Document,
        orientation: Orientation,
        reorienter: &mut Reorienter,
        visibility: &Visibility,
        defaults: &TileDefaults,
    ) -> Result<Option<(Changes, Report)>, EditError> {
        self.end_stroke(doc);
        let mut report = Report::default();
        let from: Vec<Coord3> = self.selection.tiles().collect();
        let floating = (self.floating.take()).filter(|f| f.revision == doc.revision());
        let Some(pivot) =
            (floating.as_ref().and_then(|f| f.pivot)).or_else(|| Pivot::of(from.iter().copied()))
        else {
            return Ok(Some((Changes::default(), report)));
        };
        let to = turn_tiles(&from, orientation, pivot);
        if to.iter().any(|&c| !doc.map().grid().contains(c)) {
            self.floating = floating;
            return Ok(None);
        }
        // What the selected tiles are left with: their hidden atoms and what the selection
        // covered.
        let mut target: HashMap<Coord3, Vec<Prefab>> = HashMap::new();
        for &coord in &from {
            let under = (floating.as_ref())
                .and_then(|f| f.under.get(&coord))
                .map_or(&[][..], Vec::as_slice);
            let left = replace_visible(tile_prefabs(doc, coord), under, visibility, defaults);
            target.insert(coord, left);
        }
        let mut under = HashMap::new();
        for (&old, &new) in from.iter().zip(&to) {
            let content = visible_atoms(tile_prefabs(doc, old), visibility);
            let content = reorienter.atoms(&content, orientation);
            report.add(reorienter, new);
            let current = match target.get(&new) {
                Some(prefabs) => prefabs.clone(),
                None => tile_prefabs(doc, new).to_vec(),
            };
            under.insert(new, current.clone());
            target.insert(
                new,
                replace_visible(&current, &content, visibility, defaults),
            );
        }
        let mut coords: Vec<Coord3> = target.keys().copied().collect();
        coords.sort();
        let mut tx = Transaction::new();
        for coord in coords {
            tx.set_tile(coord, target.remove(&coord).expect("listed above"));
        }
        let changes = doc.apply(orientation.name(), self.restrict(tx))?;
        self.selection = Selection::from_tiles(to);
        self.floating = Some(Floating {
            under,
            revision: doc.revision(),
            pivot: Some(pivot),
        });
        Ok(Some((changes, report)))
    }

    /// The mouse button went down.
    pub fn press(&mut self, doc: &mut Document, input: ToolInput) -> Result<ToolResult, EditError> {
        let input = without_abstract(input);
        self.end_stroke(doc);
        let mut result = ToolResult::default();
        match self.tool {
            Tool::Add => {
                if input.prefab.is_some() && input.tile.is_some() {
                    doc.begin("Add Atoms");
                    self.stroke = Some(Stroke::Add {
                        done: HashSet::new(),
                        dir: aimed_dir(&input),
                    });
                    result = self.drag(doc, input)?;
                }
            }
            Tool::Fill => {
                if let (Some(_), Some(tile)) = (input.prefab, input.tile) {
                    self.stroke = Some(Stroke::Fill {
                        start: tile,
                        end: tile,
                    });
                }
            }
            Tool::Select => {
                let adjust = if input.mods.shift {
                    Some(Adjust::Add)
                } else if input.mods.ctrl {
                    Some(Adjust::Remove)
                } else {
                    None
                };
                if let (Some(tile), Some(adjust)) = (input.tile, adjust) {
                    // Changing the selection ends what it floated over: that stays put.
                    self.floating = None;
                    self.stroke = Some(Stroke::Select {
                        start: tile,
                        adjust: Some((adjust, self.selection.clone())),
                    });
                    result = self.drag(doc, input)?;
                } else if let Some(tile) = input.tile {
                    if self.selection.contains(tile) {
                        self.stroke = Some(Stroke::MoveArea(Box::new(
                            self.start_area_move(doc, tile, input),
                        )));
                        doc.begin("Move Selection");
                    } else {
                        self.selection = Selection::rect(tile, tile);
                        self.floating = None;
                        self.stroke = Some(Stroke::Select {
                            start: tile,
                            adjust: None,
                        });
                    }
                }
            }
            Tool::Move => {
                if let Some(atom) = current_atom(doc, input).filter(|a| self.may_edit(a.coord)) {
                    result.picked = Some(atom.clone());
                    doc.begin("Move Instance");
                    self.stroke = Some(Stroke::Move(Box::new(AtomMove {
                        atom: atom.clone(),
                        nudge: None,
                    })));
                    result.changes = self.drag(doc, input)?.changes;
                }
            }
            Tool::Pick => {
                result.picked = current_atom(doc, input).cloned();
            }
            Tool::Delete if input.mods.alt => {
                if input.tile.is_some() {
                    doc.begin("Delete Tiles");
                    self.stroke = Some(Stroke::Clear(HashSet::new()));
                    result = self.drag(doc, input)?;
                }
            }
            Tool::Delete => {
                if let Some(atom) = current_atom(doc, input).filter(|a| self.may_edit(a.coord)) {
                    let tile = &doc.map().grid().get(atom.coord).expect("current").prefabs;
                    let prefabs = remove_atom(tile, atom.index, input.defaults);
                    result.changes = doc.apply("Delete Instance", one_tile(atom.coord, prefabs))?;
                }
            }
            Tool::Replace => {
                let atom = current_atom(doc, input).filter(|a| self.may_edit(a.coord));
                if let (Some(atom), Some(prefab)) = (atom, input.prefab) {
                    let tile = &doc.map().grid().get(atom.coord).expect("current").prefabs;
                    let prefabs = replace_atom(tile, atom.index, prefab, input.defaults);
                    result.changes =
                        doc.apply("Replace Instance", one_tile(atom.coord, prefabs))?;
                }
            }
            Tool::FloodFill | Tool::Circle => {
                if let Some(prefab) = input.prefab {
                    let tiles = self.shape_tiles(doc, &input);
                    let mut tx = Transaction::new();
                    for coord in tiles {
                        let prefabs = add_prefab(tile_prefabs(doc, coord), prefab, input.mods.alt);
                        tx.set_tile(coord, prefabs);
                    }
                    result.changes = doc.apply(self.tool.name(), tx)?;
                }
            }
        }
        Ok(result)
    }

    /// The tiles Flood Fill or Circle would place on if clicked now: inside the map and the
    /// focus.
    fn shape_tiles(&self, doc: &Document, input: &ToolInput) -> Vec<Coord3> {
        let Some(start) = input.tile else {
            return Vec::new();
        };
        match self.tool {
            Tool::FloodFill => self.flood_tiles(doc, start, input.visibility),
            Tool::Circle => {
                let grid = doc.map().grid();
                (input.ellipse.tiles(start).into_iter())
                    .filter(|&c| grid.contains(c) && self.may_edit(c))
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// Flood Fill's region from `start`: by turfs, or by area if the start's area is shown;
    /// within the selection if it is on that z-level, and within the focus.
    fn flood_tiles(&self, doc: &Document, start: Coord3, visibility: &Visibility) -> Vec<Coord3> {
        let area_shown = (doc.map().grid().get(start))
            .and_then(|tile| area_of(&tile.prefabs))
            .is_some_and(|area| !visibility.is_hidden(&area.path));
        let by = if area_shown {
            FloodBy::Area
        } else {
            FloodBy::Turf
        };
        let selection = if self.selection.z() == Some(start.z) {
            self.selection.clone()
        } else {
            Selection::new()
        };
        let key = FloodKey {
            start,
            revision: doc.revision(),
            by,
            selection,
            focus: self.focus.clone(),
        };
        if let Some((cached, tiles)) = &*self.flood_cache.borrow()
            && *cached == key
        {
            return tiles.clone();
        }
        let within =
            |c: Coord3| (key.selection.is_empty() || key.selection.contains(c)) && self.may_edit(c);
        let tiles: Vec<Coord3> = flood_region(doc.map(), start, by, within).tiles().collect();
        *self.flood_cache.borrow_mut() = Some((key, tiles.clone()));
        tiles
    }

    /// The mouse moved with the button down. Call it when the hovered tile changes (calling it
    /// more often is harmless).
    pub fn drag(&mut self, doc: &mut Document, input: ToolInput) -> Result<ToolResult, EditError> {
        let input = without_abstract(input);
        let mut result = ToolResult::default();
        // Something else (undo, save) committed the document's edit: the stroke is over.
        if matches!(
            self.stroke,
            Some(Stroke::Add { .. } | Stroke::Clear(_) | Stroke::MoveArea(_) | Stroke::Move(_))
        ) && !doc.is_editing()
        {
            self.stroke = None;
        }
        // Nudging needs no tile.
        if let Some(Stroke::Move(atom_move)) = &mut self.stroke {
            result.changes = drag_atom(doc, atom_move, input, self.focus.as_ref())?;
            return Ok(result);
        }
        let Some(tile) = input.tile else {
            return Ok(result);
        };
        let offset = add_offset(self.tool, &input);
        let focus = self.focus.as_ref();
        match &mut self.stroke {
            // With Shift, one atom per click, put down exactly where the mouse is.
            Some(Stroke::Add { done, .. }) if offset.is_some() && !done.is_empty() => {}
            Some(Stroke::Add { done, dir }) => {
                if let Some(prefab) = input.prefab
                    && may_edit(focus, tile)
                    && done.insert(tile)
                {
                    let prefab = with_dir(prefab, *dir, input.env);
                    let prefab = match offset {
                        Some([dx, dy]) => {
                            let x = int_var(input.env, &prefab, "pixel_x") + dx;
                            let y = int_var(input.env, &prefab, "pixel_y") + dy;
                            with_pixel_offset(&prefab, x, y, input.env)
                        }
                        None => prefab,
                    };
                    let prefabs = add_prefab(tile_prefabs(doc, tile), &prefab, input.mods.alt);
                    result.changes = doc.edit(one_tile(tile, prefabs))?;
                }
            }
            Some(Stroke::Fill { start, end }) if tile.z == start.z => *end = tile,
            Some(Stroke::Select { start, adjust }) if tile.z == start.z => {
                let rect = Selection::rect(*start, tile);
                self.selection = match adjust {
                    None => rect,
                    Some((Adjust::Add, before)) => {
                        let mut selection = before.clone();
                        selection.add(&rect);
                        selection
                    }
                    Some((Adjust::Remove, before)) => {
                        let mut selection = before.clone();
                        selection.remove(&rect);
                        selection
                    }
                };
            }
            Some(Stroke::MoveArea(area)) if tile.z == area.start.z => {
                result.changes = move_area(doc, area, tile, focus)?;
            }
            Some(Stroke::Clear(done)) => {
                if !may_edit(focus, tile) || !done.insert(tile) {
                    return Ok(result);
                }
                let prefabs =
                    clear_visible(tile_prefabs(doc, tile), input.visibility, input.defaults);
                result.changes = doc.edit(one_tile(tile, prefabs))?;
            }
            _ => {}
        }
        Ok(result)
    }

    /// The mouse button went up: finishes the stroke.
    pub fn release(
        &mut self,
        doc: &mut Document,
        input: ToolInput,
    ) -> Result<ToolResult, EditError> {
        let input = without_abstract(input);
        let mut result = ToolResult::default();
        match self.stroke.take() {
            Some(Stroke::Fill { start, end }) => {
                if let Some(prefab) = input.prefab {
                    let mut tx = Transaction::new();
                    for coord in rect_tiles(start, end, input.mods.ctrl) {
                        if !self.may_edit(coord) {
                            continue;
                        }
                        let prefabs = add_prefab(tile_prefabs(doc, coord), prefab, input.mods.alt);
                        tx.set_tile(coord, prefabs);
                    }
                    result.changes = doc.apply("Fill Atoms", tx)?;
                }
            }
            Some(Stroke::Add { .. } | Stroke::Clear(_) | Stroke::Move(_)) => {
                doc.commit();
            }
            Some(Stroke::MoveArea(area)) => self.finish_area_move(doc, *area),
            Some(Stroke::Select { .. }) | None => {}
        }
        Ok(result)
    }

    /// Starts moving the selection's contents, the mouse down on `tile`.
    fn start_area_move(&self, doc: &Document, tile: Coord3, input: ToolInput) -> AreaMove {
        let floating = self
            .floating
            .as_ref()
            .filter(|f| f.revision == doc.revision())
            .cloned();
        let mut content = Vec::new();
        let mut base = HashMap::new();
        for coord in self.selection.tiles() {
            let prefabs = tile_prefabs(doc, coord);
            content.push((coord, visible_atoms(prefabs, input.visibility)));
            let under = floating
                .as_ref()
                .and_then(|f| f.under.get(&coord))
                .map_or(&[][..], Vec::as_slice);
            base.insert(
                coord,
                replace_visible(prefabs, under, input.visibility, input.defaults),
            );
        }
        AreaMove {
            start: tile,
            offset: (0, 0),
            from: self.selection.clone(),
            content,
            base,
            original: HashMap::new(),
            visibility: input.visibility.clone(),
            defaults: input.defaults.clone(),
            floating,
        }
    }

    /// Ends a move of the selection's contents: one undo step, and the selection (still
    /// floating) where they went.
    fn finish_area_move(&mut self, doc: &mut Document, area: AreaMove) {
        let (dx, dy) = area.offset;
        if (dx, dy) == (0, 0) {
            // Back where it started: the map is as it was (no undo step), and so is what the
            // selection covers.
            doc.cancel();
            self.floating = area.floating.map(|floating| Floating {
                revision: doc.revision(),
                ..floating
            });
            return;
        }
        doc.commit();
        let mut under = HashMap::new();
        for coord in area.from.tiles() {
            let dest = Coord3::new(coord.x + dx, coord.y + dy, coord.z);
            let covered = match area.base.get(&dest) {
                Some(base) => base.clone(),
                None => area.original[&dest].clone(),
            };
            under.insert(dest, covered);
        }
        self.selection = area.from.translated(dx, dy);
        self.floating = Some(Floating {
            under,
            revision: doc.revision(),
            pivot: (area.floating.and_then(|f| f.pivot)).map(|p| p.translated(dx, dy)),
        });
    }

    /// What to highlight now, as StrongDMM's tool overlays.
    pub fn preview(&self, doc: &Document, input: ToolInput) -> Preview {
        let input = without_abstract(input);
        let mut preview = Preview::default();
        let alt = input.mods.alt;
        match &self.stroke {
            Some(Stroke::Add { done, .. }) => {
                let mark = if alt { Mark::Alt } else { Mark::Normal };
                preview.tiles = done.iter().map(|&c| (c, mark)).collect();
            }
            Some(Stroke::Clear(done)) => {
                preview.tiles = done.iter().map(|&c| (c, Mark::Erase)).collect();
            }
            Some(Stroke::Fill { start, end }) => {
                let mark = if alt { Mark::Alt } else { Mark::Normal };
                preview.area = Some((*start, *end, mark));
            }
            Some(Stroke::Select { .. } | Stroke::MoveArea(_) | Stroke::Move(_)) | None => {}
        }
        if preview.area.is_none()
            && let Some(tile) = input.tile
        {
            let mark = match self.tool {
                Tool::Delete if alt => Mark::Erase,
                _ => Mark::Normal,
            };
            preview.tiles.push((tile, mark));
        }
        if self.stroke.is_none() && input.atom.is_some() {
            preview.atom = match self.tool {
                Tool::Pick | Tool::Replace | Tool::Move => Some(Mark::Pick),
                Tool::Delete if !alt => Some(Mark::Erase),
                _ => None,
            };
        }
        if let Some(prefab) = input.prefab
            && !input.visibility.is_hidden(&prefab.path)
        {
            preview.ghost = match (&self.stroke, self.tool) {
                (Some(Stroke::Fill { start, end }), _) => rect_tiles(*start, *end, input.mods.ctrl),
                // While Add drags, the tiles it passes over are placed on at once.
                (None, Tool::Add | Tool::Fill) => input.tile.into_iter().collect(),
                (None, Tool::FloodFill | Tool::Circle) => self.shape_tiles(doc, &input),
                _ => Vec::new(),
            };
            preview.ghost.retain(|&c| self.may_edit(c));
            let mut dir = None;
            if self.stroke.is_none() {
                preview.ghost_offset = add_offset(self.tool, &input).unwrap_or_default();
                if self.tool == Tool::Add {
                    dir = aimed_dir(&input);
                }
            }
            preview.ghost_prefab = Some(with_dir(prefab, dir, input.env));
        }
        preview
    }
}

/// The input without its prefab if that is of an abstract type: nothing places one.
fn without_abstract(mut input: ToolInput) -> ToolInput {
    if let Some(env) = input.env {
        input.prefab = env.placeable(input.prefab);
    }
    input
}

/// True if a tile may be changed with this focus (any tile without one).
fn may_edit(focus: Option<&Selection>, coord: Coord3) -> bool {
    focus.is_none_or(|focus| focus.contains(coord))
}

/// `tx` without its changes to tiles outside the focus.
fn restrict(focus: Option<&Selection>, mut tx: Transaction) -> Transaction {
    if focus.is_some() {
        tx.ops.retain(|op| match op {
            Op::SetTile { coord, .. } => may_edit(focus, *coord),
            Op::Resize { .. } | Op::SetGrid(_) => true,
        });
    }
    tx
}

/// Moves the selection's contents so they are `tile - start` away from where they were. What
/// would land outside the focus is dropped.
fn move_area(
    doc: &mut Document,
    area: &mut AreaMove,
    tile: Coord3,
    focus: Option<&Selection>,
) -> Result<Changes, EditError> {
    let (dx, dy) = (tile.x - area.start.x, tile.y - area.start.y);
    if (dx, dy) == area.offset {
        return Ok(Changes::default());
    }
    let shift = |c: Coord3| Coord3::new(c.x + dx, c.y + dy, c.z);
    // As StrongDMM, the selection doesn't go past the map's edge.
    if area
        .from
        .tiles()
        .any(|c| !doc.map().grid().contains(shift(c)))
    {
        return Ok(Changes::default());
    }
    area.offset = (dx, dy);

    // Tiles not yet changed by this drag are still as they were when it started.
    let original = |area: &AreaMove, doc: &Document, c: Coord3| match area.original.get(&c) {
        Some(prefabs) => prefabs.clone(),
        None => tile_prefabs(doc, c).to_vec(),
    };
    let mut target: HashMap<Coord3, Vec<Prefab>> = HashMap::new();
    if (dx, dy) != (0, 0) {
        target.extend(area.base.iter().map(|(&c, p)| (c, p.clone())));
        for (coord, content) in &area.content {
            let dest = shift(*coord);
            let current = match target.get(&dest) {
                Some(prefabs) => prefabs.clone(),
                None => original(area, doc, dest),
            };
            let placed = replace_visible(&current, content, &area.visibility, &area.defaults);
            target.insert(dest, placed);
        }
    }
    // Tiles an earlier drag position changed and this one doesn't go back to how they were.
    for (&coord, prefabs) in &area.original {
        target.entry(coord).or_insert_with(|| prefabs.clone());
    }

    let mut tx = Transaction::new();
    let mut coords: Vec<Coord3> = target.keys().copied().collect();
    coords.sort();
    for coord in coords {
        area.original
            .entry(coord)
            .or_insert_with(|| tile_prefabs(doc, coord).to_vec());
        tx.set_tile(coord, target.remove(&coord).expect("listed above"));
    }
    doc.edit(restrict(focus, tx))
}

/// Drags an atom with the Move tool: to the hovered tile (not one outside the focus), or by pixels
/// while Shift is held.
fn drag_atom(
    doc: &mut Document,
    atom_move: &mut AtomMove,
    input: ToolInput,
    focus: Option<&Selection>,
) -> Result<Changes, EditError> {
    let atom = &atom_move.atom;
    if !input.mods.shift {
        atom_move.nudge = None;
        let Some(tile) = input.tile else {
            return Ok(Changes::default());
        };
        if tile == atom.coord || tile.z != atom.coord.z || !may_edit(focus, tile) {
            return Ok(Changes::default());
        }
        let source = remove_atom(tile_prefabs(doc, atom.coord), atom.index, input.defaults);
        let (dest, index) = place_atom(tile_prefabs(doc, tile), &atom.prefab);
        let mut tx = Transaction::new();
        tx.set_tile(atom.coord, source);
        tx.set_tile(tile, dest);
        let changes = doc.edit(tx)?;
        atom_move.atom.coord = tile;
        atom_move.atom.index = index;
        return Ok(changes);
    }

    let Some(world) = input.world else {
        return Ok(Changes::default());
    };
    let (from, x0, y0) = *atom_move.nudge.get_or_insert_with(|| {
        (
            world,
            int_var(input.env, &atom.prefab, "pixel_x"),
            int_var(input.env, &atom.prefab, "pixel_y"),
        )
    });
    // World y grows downwards, pixel_y upwards.
    let x = x0 + (world.x - from.x).trunc() as i32;
    let y = y0 - (world.y - from.y).trunc() as i32;
    let prefab = with_pixel_offset(&atom.prefab, x, y, input.env);
    if prefab == atom.prefab {
        return Ok(Changes::default());
    }
    let mut prefabs = tile_prefabs(doc, atom.coord).to_vec();
    prefabs[atom.index] = prefab.clone();
    let changes = doc.edit(one_tile(atom.coord, prefabs))?;
    atom_move.atom.prefab = prefab;
    Ok(changes)
}

/// `prefab` with `pixel_x` and `pixel_y` set; a value equal to its type's default is removed.
fn with_pixel_offset(prefab: &Prefab, x: i32, y: i32, env: Option<&Environment>) -> Prefab {
    let mut prefab = prefab.clone();
    for (name, value) in [("pixel_x", x), ("pixel_y", y)] {
        let default = env.and_then(|env| type_default(env, &prefab, name));
        set_var(
            &mut prefab,
            name,
            Constant::Float(value as f32),
            default.as_ref(),
        );
    }
    prefab
}

/// Add with Shift places an obj or mob moved by how far the mouse is from the tile's centre:
/// that distance in pixels (x right, y up). `None` when that doesn't apply.
fn add_offset(tool: Tool, input: &ToolInput) -> Option<[i32; 2]> {
    let prefab = input.prefab?;
    if tool != Tool::Add || !input.mods.shift || atom_kind(&prefab.path) != AtomKind::Movable {
        return None;
    }
    let (x, y) = from_tile_centre(input.world?);
    Some([x.round() as i32, y.round() as i32])
}

/// Where a mouse position is from the centre of its tile, in pixels (x right, y up).
fn from_tile_centre(world: Point) -> (f32, f32) {
    // Tiles start at multiples of the tile size; world y grows downwards.
    let half = TILE_SIZE / 2.0;
    let x = world.x.rem_euclid(TILE_SIZE) - half;
    let y = half - world.y.rem_euclid(TILE_SIZE);
    (x, y)
}

/// The dir Add places with while aiming (the toggle or Ctrl). `None` when not aiming, or where
/// the mouse leaves the prefab's own dir.
fn aimed_dir(input: &ToolInput) -> Option<i32> {
    if !(input.aim || input.mods.ctrl) {
        return None;
    }
    let (x, y) = from_tile_centre(input.world?);
    dir_at(x, y, input.prefab_dirs)
}

/// The dir a point of a tile (pixels from its centre, x right, y up) stands for, with an icon
/// state of `count` dirs: of four, that of the nearest edge; of eight, that of the cell of a 3×3
/// grid, whose centre stands for none. A state with one dir has nothing to pick.
fn dir_at(x: f32, y: f32, count: u32) -> Option<i32> {
    const NORTH: i32 = 1;
    const SOUTH: i32 = 2;
    const EAST: i32 = 4;
    const WEST: i32 = 8;
    match count {
        8.. => {
            let third = TILE_SIZE / 6.0;
            let side = |v: f32, low, high| match v {
                v if v < -third => low,
                v if v > third => high,
                _ => 0,
            };
            let dir = side(x, WEST, EAST) | side(y, SOUTH, NORTH);
            (dir != 0).then_some(dir)
        }
        4..=7 => Some(if x.abs() > y.abs() {
            if x > 0.0 { EAST } else { WEST }
        } else if y > 0.0 {
            NORTH
        } else {
            SOUTH
        }),
        _ => None,
    }
}

/// `prefab` turned to `dir`, if there is one; its type's default removes the var.
fn with_dir(prefab: &Prefab, dir: Option<i32>, env: Option<&Environment>) -> Prefab {
    let mut prefab = prefab.clone();
    if let Some(dir) = dir {
        let default = env.and_then(|env| type_default(env, &prefab, "dir"));
        set_var(
            &mut prefab,
            "dir",
            Constant::Float(dir as f32),
            default.as_ref(),
        );
    }
    prefab
}

/// Edits one atom's tile (the tile menu's edits). `edit` gets the tile's prefabs and the atom's
/// index and returns the new prefabs. An atom no longer on the map is left alone.
///
/// Normally one undo step named `name`. With `live` (a quick-edit field being dragged) the edit
/// joins the document's edit in progress, starting one if there is none; the caller commits it
/// when the field is let go.
pub fn edit_atom(
    doc: &mut Document,
    atom: &AtomRef,
    name: &str,
    live: bool,
    edit: impl FnOnce(&[Prefab], usize) -> Vec<Prefab>,
) -> Result<Changes, EditError> {
    if !atom.is_current(doc.map()) {
        return Ok(Changes::default());
    }
    let prefabs = edit(tile_prefabs(doc, atom.coord), atom.index);
    let tx = one_tile(atom.coord, prefabs);
    if live {
        if !doc.is_editing() {
            doc.begin(name);
        }
        doc.edit(tx)
    } else {
        doc.apply(name, tx)
    }
}

/// The input's atom, if it is still on the map.
fn current_atom<'a>(doc: &Document, input: ToolInput<'a>) -> Option<&'a AtomRef> {
    input.atom.filter(|atom| atom.is_current(doc.map()))
}

fn tile_prefabs(doc: &Document, coord: Coord3) -> &[Prefab] {
    &doc.map()
        .grid()
        .get(coord)
        .expect("tools get tiles inside the map")
        .prefabs
}

fn one_tile(coord: Coord3, prefabs: Vec<Prefab>) -> Transaction {
    let mut tx = Transaction::new();
    tx.set_tile(coord, prefabs);
    tx
}

/// The tiles of the rectangle with corners `a` and `b` (on `a`'s z-level), or only its border.
fn rect_tiles(a: Coord3, b: Coord3, border_only: bool) -> Vec<Coord3> {
    let (x0, x1) = (a.x.min(b.x), a.x.max(b.x));
    let (y0, y1) = (a.y.min(b.y), a.y.max(b.y));
    let mut tiles = Vec::new();
    for y in y0..=y1 {
        for x in x0..=x1 {
            let inner = x > x0 && x < x1 && y > y0 && y < y1;
            if !(border_only && inner) {
                tiles.push(Coord3::new(x, y, a.z));
            }
        }
    }
    tiles
}

#[cfg(test)]
mod tests;
