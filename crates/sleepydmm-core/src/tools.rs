//! Map tools, as StrongDMM's (`wsmap/tools/`): the UI reports mouse presses, drags and releases
//! on tiles, and the tool edits the [`Document`].
//!
//! A stroke (press, drag, release) is one undo step. Tools that edit while dragging (Add, Delete
//! with Alt) use [`Document::begin`]/[`edit`](Document::edit)/[`commit`](Document::commit), so the
//! map changes under the mouse; Fill edits on release. Alt and Ctrl are read when each tile is
//! edited, as StrongDMM reads them every frame.

use std::collections::HashSet;

use sleepydmm_map::{Changes, Coord3, EditError, GridMap, Prefab, Transaction};

use crate::Document;
use crate::tile_edit::{TileDefaults, add_prefab, clear_visible, remove_atom, replace_atom};
use crate::view::Visibility;

/// The tools of stage 4a; Select and Move come in 4b.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tool {
    Add,
    Fill,
    Pick,
    Delete,
    Replace,
}

impl Tool {
    pub const ALL: [Tool; 5] = [
        Tool::Add,
        Tool::Fill,
        Tool::Pick,
        Tool::Delete,
        Tool::Replace,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Add => "Add",
            Tool::Fill => "Fill",
            Tool::Pick => "Pick",
            Tool::Delete => "Delete",
            Tool::Replace => "Replace",
        }
    }

    /// What the tool does and how Alt and Ctrl change it, for tooltips.
    pub fn help(self) -> &'static str {
        match self {
            Tool::Add => {
                "Place the selected prefab: objs on top, a turf or area replaces the old one.\n\
                 Hold Alt: an obj replaces every obj, a turf or area is stacked."
            }
            Tool::Fill => {
                "Drag a rectangle to fill it with the selected prefab, placed as by Add.\n\
                 Hold Alt: place as Add with Alt. Hold Ctrl: fill only the border."
            }
            Tool::Pick => "Select the atom under the mouse.",
            Tool::Delete => {
                "Delete the atom under the mouse.\n\
                 Hold Alt: drag to delete every visible atom on the tiles."
            }
            Tool::Replace => "Replace the atom under the mouse with the selected prefab.",
        }
    }
}

/// Modifier keys held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolMods {
    pub alt: bool,
    pub ctrl: bool,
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
}

/// What a tool sees at a moment: the mouse, the keys and the editor state it uses.
#[derive(Debug, Clone, Copy)]
pub struct ToolInput<'a> {
    /// The tile under the mouse on the current z-level, `None` outside the map.
    pub tile: Option<Coord3>,
    /// The atom under the mouse.
    pub atom: Option<&'a AtomRef>,
    /// The prefab Add, Fill and Replace place.
    pub prefab: Option<&'a Prefab>,
    pub mods: ToolMods,
    pub visibility: &'a Visibility,
    pub defaults: &'a TileDefaults,
}

/// What a tool call did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolResult {
    /// Tiles changed, to redraw.
    pub changes: Changes,
    /// The atom Pick picked.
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
}

/// A stroke in progress.
#[derive(Debug, Clone)]
enum Stroke {
    /// Add: tiles placed on so far, each once per stroke (StrongDMM's `editedTiles`).
    Add(HashSet<Coord3>),
    /// Fill: the rectangle's corners.
    Fill { start: Coord3, end: Coord3 },
    /// Delete with Alt: tiles cleared so far.
    Clear(HashSet<Coord3>),
}

/// The selected tool and its stroke in progress.
#[derive(Debug, Clone)]
pub struct ToolState {
    tool: Tool,
    stroke: Option<Stroke>,
}

impl Default for ToolState {
    fn default() -> ToolState {
        ToolState::new(Tool::Add)
    }
}

impl ToolState {
    pub fn new(tool: Tool) -> ToolState {
        ToolState { tool, stroke: None }
    }

    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// True while a stroke is in progress.
    pub fn is_active(&self) -> bool {
        self.stroke.is_some()
    }

    /// Switches tool. A stroke in progress is finished: what it already changed stays, as one
    /// undo step; a Fill not yet released is dropped.
    pub fn set_tool(&mut self, doc: &mut Document, tool: Tool) {
        if tool != self.tool {
            self.end_stroke(doc);
            self.tool = tool;
        }
    }

    /// Ends a stroke without finishing it (the mouse left, the tab changed): what it changed
    /// stays as one undo step.
    pub fn end_stroke(&mut self, doc: &mut Document) {
        if self.stroke.take().is_some() {
            doc.commit();
        }
    }

    /// The mouse button went down.
    pub fn press(&mut self, doc: &mut Document, input: ToolInput) -> Result<ToolResult, EditError> {
        self.end_stroke(doc);
        let mut result = ToolResult::default();
        match self.tool {
            Tool::Add => {
                if input.prefab.is_some() && input.tile.is_some() {
                    doc.begin("Add Atoms");
                    self.stroke = Some(Stroke::Add(HashSet::new()));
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
                if let Some(atom) = current_atom(doc, input) {
                    let tile = &doc.map().grid().get(atom.coord).expect("current").prefabs;
                    let prefabs = remove_atom(tile, atom.index, input.defaults);
                    result.changes = doc.apply("Delete Instance", one_tile(atom.coord, prefabs))?;
                }
            }
            Tool::Replace => {
                if let (Some(atom), Some(prefab)) = (current_atom(doc, input), input.prefab) {
                    let tile = &doc.map().grid().get(atom.coord).expect("current").prefabs;
                    let prefabs = replace_atom(tile, atom.index, prefab, input.defaults);
                    result.changes =
                        doc.apply("Replace Instance", one_tile(atom.coord, prefabs))?;
                }
            }
        }
        Ok(result)
    }

    /// The mouse moved with the button down. Call it when the hovered tile changes (calling it
    /// more often is harmless).
    pub fn drag(&mut self, doc: &mut Document, input: ToolInput) -> Result<ToolResult, EditError> {
        let mut result = ToolResult::default();
        let Some(tile) = input.tile else {
            return Ok(result);
        };
        // Something else (undo, save) committed the document's edit: the stroke is over.
        if matches!(self.stroke, Some(Stroke::Add(_) | Stroke::Clear(_))) && !doc.is_editing() {
            self.stroke = None;
        }
        match &mut self.stroke {
            Some(Stroke::Add(done)) => {
                if let Some(prefab) = input.prefab
                    && done.insert(tile)
                {
                    let prefabs = add_prefab(tile_prefabs(doc, tile), prefab, input.mods.alt);
                    result.changes = doc.edit(one_tile(tile, prefabs))?;
                }
            }
            Some(Stroke::Fill { start, end }) if tile.z == start.z => *end = tile,
            Some(Stroke::Clear(done)) => {
                if !done.insert(tile) {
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
        let mut result = ToolResult::default();
        match self.stroke.take() {
            Some(Stroke::Fill { start, end }) => {
                if let Some(prefab) = input.prefab {
                    let mut tx = Transaction::new();
                    for coord in rect_tiles(start, end, input.mods.ctrl) {
                        let prefabs = add_prefab(tile_prefabs(doc, coord), prefab, input.mods.alt);
                        tx.set_tile(coord, prefabs);
                    }
                    result.changes = doc.apply("Fill Atoms", tx)?;
                }
            }
            Some(Stroke::Add(_) | Stroke::Clear(_)) => {
                doc.commit();
            }
            None => {}
        }
        Ok(result)
    }

    /// What to highlight now, as StrongDMM's tool overlays.
    pub fn preview(&self, input: ToolInput) -> Preview {
        let mut preview = Preview::default();
        let alt = input.mods.alt;
        match &self.stroke {
            Some(Stroke::Add(done)) => {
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
            None => {}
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
                Tool::Pick | Tool::Replace => Some(Mark::Pick),
                Tool::Delete if !alt => Some(Mark::Erase),
                _ => None,
            };
        }
        preview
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
