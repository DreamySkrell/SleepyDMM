use super::*;
use crate::shapes::Ellipse;

fn prefabs(paths: &[&str]) -> Vec<Prefab> {
    paths.iter().map(|&p| Prefab::from_path(p)).collect()
}

/// A 3×3×2 map of floor in a hall.
fn doc() -> Document {
    Document::new(GridMap::new(
        Coord3::new(3, 3, 2),
        prefabs(&["/turf/floor", "/area/hall"]),
    ))
}

fn paths_at(doc: &Document, x: i32, y: i32) -> Vec<String> {
    doc.map()
        .grid()
        .get(Coord3::new(x, y, 1))
        .unwrap()
        .prefabs
        .iter()
        .map(|p| p.path.clone())
        .collect()
}

fn defaults() -> TileDefaults {
    TileDefaults {
        turf: Prefab::from_path("/turf/space"),
        area: Prefab::from_path("/area/space"),
    }
}

/// Builds tool inputs for a test.
struct Env {
    visibility: Visibility,
    defaults: TileDefaults,
    prefab: Option<Prefab>,
    mods: ToolMods,
    aim: bool,
    prefab_dirs: u32,
    ellipse: Ellipse,
}

impl Env {
    fn new(prefab: Option<&str>) -> Env {
        Env {
            visibility: Visibility::new(),
            defaults: defaults(),
            prefab: prefab.map(Prefab::from_path),
            mods: ToolMods::default(),
            aim: false,
            prefab_dirs: 1,
            ellipse: Ellipse::default(),
        }
    }

    fn at(&self, x: i32, y: i32) -> ToolInput<'_> {
        self.input(Some(Coord3::new(x, y, 1)), None)
    }

    fn input<'a>(&'a self, tile: Option<Coord3>, atom: Option<&'a AtomRef>) -> ToolInput<'a> {
        ToolInput {
            tile,
            world: None,
            atom,
            prefab: self.prefab.as_ref(),
            mods: self.mods,
            aim: self.aim,
            prefab_dirs: self.prefab_dirs,
            ellipse: self.ellipse,
            visibility: &self.visibility,
            defaults: &self.defaults,
            env: None,
        }
    }
}

/// Undoes everything and checks the map is back to `before`.
fn assert_undo_restores(doc: &mut Document, before: &GridMap) {
    while doc.undo().is_some() {}
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn add_places_once_per_tile_per_stroke_as_one_step() {
    let mut doc = doc();
    let before = doc.map().clone();
    let env = Env::new(Some("/obj/lamp"));
    let mut tools = ToolState::new(Tool::Add);

    let result = tools.press(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(result.changes.tiles, [Coord3::new(1, 1, 1)]);
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    // Back over a tile already placed on: nothing more.
    let again = tools.drag(&mut doc, env.at(1, 1)).unwrap();
    assert!(again.changes.is_empty());
    tools.drag(&mut doc, env.input(None, None)).unwrap();
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert!(!tools.is_active());

    assert_eq!(
        paths_at(&doc, 1, 1),
        ["/obj/lamp", "/turf/floor", "/area/hall"]
    );
    assert_eq!(
        paths_at(&doc, 2, 1),
        ["/obj/lamp", "/turf/floor", "/area/hall"]
    );
    assert_eq!(paths_at(&doc, 3, 1), ["/turf/floor", "/area/hall"]);
    assert_eq!(doc.undo_name(), Some("Add Atoms"));
    doc.undo();
    assert!(!doc.can_undo());
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn add_replaces_turfs_and_alt_replaces_objs() {
    let mut doc = doc();
    let mut env = Env::new(Some("/turf/wall"));
    let mut tools = ToolState::new(Tool::Add);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.release(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/wall", "/area/hall"]);

    env.prefab = Some(Prefab::from_path("/obj/a"));
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.release(&mut doc, env.at(1, 1)).unwrap();
    env.prefab = Some(Prefab::from_path("/obj/b"));
    env.mods.alt = true;
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.release(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/obj/b", "/turf/wall", "/area/hall"]);
}

#[test]
fn add_without_a_prefab_or_outside_the_map_does_nothing() {
    let mut doc = doc();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Add);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    assert!(!tools.is_active());
    let env = Env::new(Some("/obj/lamp"));
    tools.press(&mut doc, env.input(None, None)).unwrap();
    assert!(!tools.is_active());
    assert!(!doc.can_undo());
}

#[test]
fn fill_fills_the_rectangle_on_release() {
    let mut doc = doc();
    let before = doc.map().clone();
    let env = Env::new(Some("/obj/lamp"));
    let mut tools = ToolState::new(Tool::Fill);
    tools.press(&mut doc, env.at(3, 3)).unwrap();
    tools.drag(&mut doc, env.at(2, 2)).unwrap();
    // Nothing changes until release.
    assert_eq!(doc.map().grid(), before.grid());
    assert_eq!(
        tools.preview(&doc, env.at(2, 2)).area,
        Some((Coord3::new(3, 3, 1), Coord3::new(2, 2, 1), Mark::Normal))
    );
    let result = tools.release(&mut doc, env.at(2, 2)).unwrap();
    assert_eq!(result.changes.tiles.len(), 4);
    for (x, y) in [(2, 2), (3, 2), (2, 3), (3, 3)] {
        assert_eq!(paths_at(&doc, x, y)[0], "/obj/lamp");
    }
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/floor", "/area/hall"]);
    assert_eq!(doc.undo_name(), Some("Fill Atoms"));
    assert_undo_restores(&mut doc, &before);
}

#[test]
fn fill_with_ctrl_fills_the_border() {
    let mut doc = doc();
    let mut env = Env::new(Some("/turf/wall"));
    env.mods.ctrl = true;
    let mut tools = ToolState::new(Tool::Fill);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(3, 3)).unwrap();
    let result = tools.release(&mut doc, env.at(3, 3)).unwrap();
    assert_eq!(result.changes.tiles.len(), 8);
    assert_eq!(paths_at(&doc, 2, 2), ["/turf/floor", "/area/hall"]);
    assert_eq!(paths_at(&doc, 1, 2), ["/turf/wall", "/area/hall"]);
}

#[test]
fn pick_returns_the_hovered_atom_if_current() {
    let mut doc = doc();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Pick);
    let atom = AtomRef::at(doc.map(), Coord3::new(2, 2, 1), 0).unwrap();
    assert_eq!(atom.prefab.path, "/turf/floor");
    let result = tools
        .press(&mut doc, env.input(Some(atom.coord), Some(&atom)))
        .unwrap();
    assert_eq!(result.picked, Some(atom.clone()));
    // A stale reference picks nothing.
    let stale = AtomRef {
        prefab: Prefab::from_path("/obj/gone"),
        ..atom
    };
    let result = tools
        .press(&mut doc, env.input(Some(stale.coord), Some(&stale)))
        .unwrap();
    assert_eq!(result.picked, None);
    assert!(!doc.can_undo());
}

#[test]
fn delete_removes_the_hovered_atom_and_restores_defaults() {
    let mut doc = doc();
    let before = doc.map().clone();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Delete);
    let turf = AtomRef::at(doc.map(), Coord3::new(1, 1, 1), 0).unwrap();
    tools
        .press(&mut doc, env.input(Some(turf.coord), Some(&turf)))
        .unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/hall"]);
    assert_eq!(doc.undo_name(), Some("Delete Instance"));
    // The reference is stale now: deleting again does nothing.
    tools
        .press(&mut doc, env.input(Some(turf.coord), Some(&turf)))
        .unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/hall"]);
    assert_undo_restores(&mut doc, &before);
}

#[test]
fn alt_delete_clears_visible_atoms_while_dragging() {
    let mut doc = doc();
    let mut env = Env::new(Some("/obj/lamp"));
    let mut tools = ToolState::new(Tool::Fill);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(3, 3)).unwrap();
    tools.release(&mut doc, env.at(3, 3)).unwrap();
    let before = doc.map().clone();

    env.mods.alt = true;
    env.visibility.set_hidden("/area", true);
    tools.set_tool(&mut doc, Tool::Delete);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    assert!(tools.is_active());
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(
        tools.preview(&doc, env.at(2, 1)).tiles.len(),
        3, // two cleared, plus the hovered tile
    );
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/hall"]);
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/space", "/area/hall"]);
    assert_eq!(paths_at(&doc, 3, 1)[0], "/obj/lamp");
    assert_eq!(doc.undo_name(), Some("Delete Tiles"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn replace_swaps_the_hovered_atom() {
    let mut doc = doc();
    let before = doc.map().clone();
    let env = Env::new(Some("/turf/wall"));
    let mut tools = ToolState::new(Tool::Replace);
    let turf = AtomRef::at(doc.map(), Coord3::new(1, 1, 1), 0).unwrap();
    tools
        .press(&mut doc, env.input(Some(turf.coord), Some(&turf)))
        .unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/wall", "/area/hall"]);
    assert_eq!(doc.undo_name(), Some("Replace Instance"));
    assert_undo_restores(&mut doc, &before);
}

#[test]
fn switching_tool_mid_stroke_keeps_it_as_one_step() {
    let mut doc = doc();
    let env = Env::new(Some("/obj/lamp"));
    let mut tools = ToolState::new(Tool::Add);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.set_tool(&mut doc, Tool::Pick);
    assert!(!tools.is_active());
    assert!(!doc.is_editing());
    assert_eq!(doc.undo_name(), Some("Add Atoms"));
    doc.undo();
    assert!(!doc.can_undo());
}

#[test]
fn preview_marks_follow_the_tool() {
    let doc = doc();
    let mut env = Env::new(None);
    let atom = AtomRef::at(doc.map(), Coord3::new(1, 1, 1), 0).unwrap();
    let preview = |tool, env: &Env| {
        ToolState::new(tool).preview(&doc, env.input(Some(atom.coord), Some(&atom)))
    };
    assert_eq!(preview(Tool::Pick, &env).atom, Some(Mark::Pick));
    assert_eq!(preview(Tool::Replace, &env).atom, Some(Mark::Pick));
    assert_eq!(preview(Tool::Delete, &env).atom, Some(Mark::Erase));
    assert_eq!(preview(Tool::Add, &env).atom, None);
    assert_eq!(
        preview(Tool::Add, &env).tiles,
        [(Coord3::new(1, 1, 1), Mark::Normal)]
    );
    env.mods.alt = true;
    assert_eq!(preview(Tool::Delete, &env).atom, None);
    assert_eq!(
        preview(Tool::Delete, &env).tiles,
        [(Coord3::new(1, 1, 1), Mark::Erase)]
    );
}

#[test]
fn rect_tiles_covers_any_corner_order() {
    let a = Coord3::new(3, 1, 2);
    let b = Coord3::new(1, 2, 2);
    assert_eq!(rect_tiles(a, b, false).len(), 6);
    assert!(rect_tiles(a, b, false).iter().all(|c| c.z == 2));
    // A 3×2 rectangle is all border.
    assert_eq!(rect_tiles(a, b, true).len(), 6);
    let big = rect_tiles(Coord3::new(1, 1, 1), Coord3::new(4, 4, 1), true);
    assert_eq!(big.len(), 12);
}

#[test]
fn undo_mid_stroke_ends_it() {
    let mut doc = doc();
    let before = doc.map().clone();
    let env = Env::new(Some("/obj/lamp"));
    let mut tools = ToolState::new(Tool::Add);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
    // Dragging on places nothing more, and doesn't panic.
    let result = tools.drag(&mut doc, env.at(2, 1)).unwrap();
    assert!(result.changes.is_empty());
    assert!(!tools.is_active());
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(doc.map().grid(), before.grid());
}

/// Undoes back to the last setup step and checks the map is `before`.
fn undo_to_setup(doc: &mut Document, before: &GridMap) {
    while doc.undo_name().is_some_and(|name| name != "setup") {
        doc.undo();
    }
    assert_eq!(doc.map().grid(), before.grid());
}

/// Sets a tile of `doc` (z = 1) as a setup step of its own.
fn put(doc: &mut Document, x: i32, y: i32, paths: &[&str]) {
    let mut tx = Transaction::new();
    tx.set_tile(Coord3::new(x, y, 1), prefabs(paths));
    doc.apply("setup", tx).unwrap();
}

fn tile(x: i32, y: i32) -> Coord3 {
    Coord3::new(x, y, 1)
}

/// Drags the Select tool from one tile to another.
fn select(tools: &mut ToolState, doc: &mut Document, env: &Env, from: (i32, i32), to: (i32, i32)) {
    tools.press(doc, env.at(from.0, from.1)).unwrap();
    tools.drag(doc, env.at(to.0, to.1)).unwrap();
    tools.release(doc, env.at(to.0, to.1)).unwrap();
}

#[test]
fn select_drags_out_a_rectangle_without_editing() {
    let mut doc = doc();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(tools.selection().len(), 1);
    tools.drag(&mut doc, env.at(2, 3)).unwrap();
    assert_eq!(tools.selection().len(), 6);
    tools.release(&mut doc, env.at(2, 3)).unwrap();
    assert!(!doc.can_undo());
    assert_eq!(
        tools.target_tiles(Some(tile(3, 3))).len(),
        6,
        "copy and delete act on the selection"
    );
    // A new press outside makes a new selection.
    select(&mut tools, &mut doc, &env, (3, 3), (3, 3));
    assert_eq!(tools.selection().tiles().collect::<Vec<_>>(), [tile(3, 3)]);
    // Leaving the tool deselects; then the hovered tile is the target.
    tools.set_tool(&mut doc, Tool::Add);
    assert!(tools.selection().is_empty());
    assert_eq!(tools.target_tiles(Some(tile(1, 1))), [tile(1, 1)]);
    assert!(tools.target_tiles(None).is_empty());
}

#[test]
fn shift_adds_to_and_ctrl_takes_from_the_selection() {
    let mut doc = doc();
    let mut env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));
    env.mods.shift = true;
    // Starting inside the selection adjusts rather than moves.
    select(&mut tools, &mut doc, &env, (1, 1), (3, 1));
    select(&mut tools, &mut doc, &env, (3, 3), (3, 3));
    assert_eq!(tools.selection().len(), 4);
    env.mods = ToolMods {
        ctrl: true,
        ..ToolMods::default()
    };
    tools.press(&mut doc, env.at(2, 1)).unwrap();
    tools.drag(&mut doc, env.at(3, 3)).unwrap();
    assert_eq!(tools.selection().tiles().collect::<Vec<_>>(), [tile(1, 1)]);
    // Dragging back takes out less: the rectangle is taken from the selection at the press.
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(
        tools.selection().tiles().collect::<Vec<_>>(),
        [tile(1, 1), tile(3, 1), tile(3, 3)]
    );
    assert!(!doc.can_undo(), "selecting edits nothing");
}

#[test]
fn adjusting_ends_floating() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/floor", "/area/hall"]);
    let mut env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));
    select(&mut tools, &mut doc, &env, (1, 1), (2, 1));
    env.mods.shift = true;
    select(&mut tools, &mut doc, &env, (1, 2), (1, 2));
    env.mods.shift = false;
    // Moving on no longer brings back what the lamp floated over: tile (2, 1) is left cleared.
    select(&mut tools, &mut doc, &env, (2, 1), (2, 2));
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/space", "/area/space"]);
    assert_eq!(paths_at(&doc, 2, 2)[0], "/obj/lamp");
}

#[test]
fn select_switches_tool_and_replaces_the_selection() {
    let mut doc = doc();
    let mut tools = ToolState::new(Tool::Add);
    tools.select(&mut doc, Selection::rect(tile(1, 1), tile(2, 2)));
    assert_eq!(tools.tool(), Tool::Select);
    assert_eq!(tools.selection().len(), 4);
}

#[test]
fn dragging_the_selection_moves_its_contents_as_one_step() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/wall", "/area/hall"]);
    let before = doc.map().clone();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));

    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    // Everything is visible: the turf and area move too, and defaults fill the hole.
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/space"]);
    assert_eq!(
        paths_at(&doc, 2, 1),
        ["/obj/lamp", "/turf/wall", "/area/hall"]
    );
    tools.drag(&mut doc, env.at(3, 2)).unwrap();
    // The tile passed over is as it was.
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/floor", "/area/hall"]);
    assert_eq!(
        paths_at(&doc, 3, 2),
        ["/obj/lamp", "/turf/wall", "/area/hall"]
    );
    // Off the map: stays where it was.
    tools.drag(&mut doc, env.at(4, 2)).unwrap();
    assert_eq!(paths_at(&doc, 3, 2)[0], "/obj/lamp");
    tools.release(&mut doc, env.at(3, 2)).unwrap();

    assert_eq!(tools.selection().tiles().collect::<Vec<_>>(), [tile(3, 2)]);
    assert_eq!(doc.undo_name(), Some("Move Selection"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn dragging_back_to_the_start_changes_nothing() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/wall", "/area/hall"]);
    let before = doc.map().clone();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 2)).unwrap();
    tools.drag(&mut doc, env.at(1, 1)).unwrap();
    tools.release(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(doc.map().grid(), before.grid());
    assert_eq!(doc.undo_name(), Some("setup"));
}

#[test]
fn moving_keeps_hidden_atoms_in_place() {
    let mut doc = doc();
    put(
        &mut doc,
        1,
        1,
        &["/obj/lamp", "/mob/cat", "/turf/wall", "/area/hall"],
    );
    put(
        &mut doc,
        2,
        1,
        &["/obj/x", "/mob/dog", "/turf/floor", "/area/office"],
    );
    let mut env = Env::new(None);
    env.visibility.set_hidden("/mob", true);
    env.visibility.set_hidden("/area", true);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(
        paths_at(&doc, 1, 1),
        ["/mob/cat", "/turf/space", "/area/hall"]
    );
    assert_eq!(
        paths_at(&doc, 2, 1),
        ["/mob/dog", "/obj/lamp", "/turf/wall", "/area/office"]
    );
}

#[test]
fn a_moved_selection_floats_over_what_it_covers() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/floor", "/area/hall"]);
    put(&mut doc, 2, 1, &["/obj/table", "/turf/floor", "/area/hall"]);
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));
    // Over the table...
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(paths_at(&doc, 2, 1)[0], "/obj/lamp");
    // ...and on: the table comes back.
    tools.press(&mut doc, env.at(2, 1)).unwrap();
    tools.drag(&mut doc, env.at(3, 1)).unwrap();
    tools.release(&mut doc, env.at(3, 1)).unwrap();
    assert_eq!(
        paths_at(&doc, 2, 1),
        ["/obj/table", "/turf/floor", "/area/hall"]
    );
    assert_eq!(paths_at(&doc, 3, 1)[0], "/obj/lamp");
    // Each move is its own undo step.
    doc.undo();
    assert_eq!(paths_at(&doc, 2, 1)[0], "/obj/lamp");
    doc.undo();
    assert_eq!(paths_at(&doc, 1, 1)[0], "/obj/lamp");
    assert_eq!(paths_at(&doc, 2, 1)[0], "/obj/table");
}

#[test]
fn any_other_edit_ends_the_floating() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/floor", "/area/hall"]);
    put(&mut doc, 2, 1, &["/obj/table", "/turf/floor", "/area/hall"]);
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    put(&mut doc, 3, 3, &["/turf/wall", "/area/hall"]);
    tools.press(&mut doc, env.at(2, 1)).unwrap();
    tools.drag(&mut doc, env.at(3, 1)).unwrap();
    tools.release(&mut doc, env.at(3, 1)).unwrap();
    // The table isn't brought back over a map that changed since.
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/space", "/area/space"]);
}

#[test]
fn undo_during_a_move_ends_it() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/floor", "/area/hall"]);
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (1, 1));
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    doc.undo();
    assert_eq!(paths_at(&doc, 1, 1)[0], "/obj/lamp");
    tools.drag(&mut doc, env.at(3, 1)).unwrap();
    tools.release(&mut doc, env.at(3, 1)).unwrap();
    assert_eq!(paths_at(&doc, 3, 1), ["/turf/floor", "/area/hall"]);
    assert_eq!(tools.selection().tiles().collect::<Vec<_>>(), [tile(1, 1)]);
}

#[test]
fn copy_cut_and_delete_act_on_the_target_tiles() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/wall", "/area/hall"]);
    let before = doc.map().clone();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Add);
    let clip = tools.copy(&doc, Some(tile(1, 1)), &env.visibility).unwrap();
    assert_eq!(clip.len(), 1);
    let (cut, _) = tools
        .cut(&mut doc, Some(tile(1, 1)), &env.visibility, &env.defaults)
        .unwrap();
    assert_eq!(cut.unwrap().len(), 1);
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/space"]);
    assert_eq!(doc.undo_name(), Some("Cut Tiles"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());

    tools.set_tool(&mut doc, Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (2, 1));
    tools
        .delete_tiles(&mut doc, Some(tile(3, 3)), &env.visibility, &env.defaults)
        .unwrap();
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/space", "/area/space"]);
    assert_eq!(paths_at(&doc, 3, 3), ["/turf/floor", "/area/hall"]);
    assert_eq!(doc.undo_name(), Some("Delete Tiles"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn paste_selects_the_pasted_tiles_and_they_float() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/wall", "/area/hall"]);
    put(&mut doc, 2, 2, &["/obj/table", "/turf/floor", "/area/hall"]);
    let before = doc.map().clone();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Add);
    let clip = tools.copy(&doc, Some(tile(1, 1)), &env.visibility).unwrap();
    tools
        .paste(&mut doc, &clip, tile(2, 2), &env.defaults)
        .unwrap();
    assert_eq!(tools.tool(), Tool::Select);
    assert_eq!(tools.selection().tiles().collect::<Vec<_>>(), [tile(2, 2)]);
    assert_eq!(
        paths_at(&doc, 2, 2),
        ["/obj/lamp", "/turf/wall", "/area/hall"]
    );
    assert_eq!(doc.undo_name(), Some("Paste Tiles"));

    // Moving the pasted tile on brings back the table it was pasted over.
    tools.press(&mut doc, env.at(2, 2)).unwrap();
    tools.drag(&mut doc, env.at(3, 3)).unwrap();
    tools.release(&mut doc, env.at(3, 3)).unwrap();
    assert_eq!(
        paths_at(&doc, 2, 2),
        ["/obj/table", "/turf/floor", "/area/hall"]
    );
    assert_eq!(
        paths_at(&doc, 3, 3),
        ["/obj/lamp", "/turf/wall", "/area/hall"]
    );
    undo_to_setup(&mut doc, &before);
}

#[test]
fn move_drags_an_atom_to_another_tile() {
    let mut doc = doc();
    put(
        &mut doc,
        1,
        1,
        &["/obj/lamp", "/obj/box", "/turf/floor", "/area/hall"],
    );
    put(&mut doc, 2, 2, &["/obj/table", "/turf/floor", "/area/hall"]);
    let before = doc.map().clone();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Move);
    let atom = AtomRef::at(doc.map(), tile(1, 1), 0).unwrap();
    let result = tools
        .press(&mut doc, env.input(Some(tile(1, 1)), Some(&atom)))
        .unwrap();
    assert_eq!(result.picked, Some(atom));
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.drag(&mut doc, env.at(2, 2)).unwrap();
    tools.release(&mut doc, env.at(2, 2)).unwrap();
    assert_eq!(
        paths_at(&doc, 1, 1),
        ["/obj/box", "/turf/floor", "/area/hall"]
    );
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/floor", "/area/hall"]);
    assert_eq!(
        paths_at(&doc, 2, 2),
        ["/obj/table", "/obj/lamp", "/turf/floor", "/area/hall"]
    );
    assert_eq!(doc.undo_name(), Some("Move Instance"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn moving_a_turf_replaces_the_turf_it_lands_on() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/turf/wall", "/area/hall"]);
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Move);
    let atom = AtomRef::at(doc.map(), tile(1, 1), 0).unwrap();
    tools
        .press(&mut doc, env.input(Some(tile(1, 1)), Some(&atom)))
        .unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/hall"]);
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/wall", "/area/hall"]);
}

#[test]
fn shift_drag_nudges_by_pixels() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/floor", "/area/hall"]);
    let before = doc.map().clone();
    let mut env = Env::new(None);
    env.mods.shift = true;
    let mut tools = ToolState::new(Tool::Move);
    let atom = AtomRef::at(doc.map(), tile(1, 1), 0).unwrap();
    let at = |x: f32, y: f32| ToolInput {
        world: Some(Point::new(x, y)),
        ..env.input(Some(tile(1, 1)), Some(&atom))
    };
    tools.press(&mut doc, at(10.0, 10.0)).unwrap();
    tools.drag(&mut doc, at(15.7, 13.0)).unwrap();
    // Right 5, down 3 (world y grows downwards).
    let lamp = &doc.map().grid().get(tile(1, 1)).unwrap().prefabs[0];
    assert_eq!(lamp.vars.get("pixel_x"), Some(&Constant::Float(5.0)));
    assert_eq!(lamp.vars.get("pixel_y"), Some(&Constant::Float(-3.0)));
    // Outside the map, still nudging.
    let outside = ToolInput {
        tile: None,
        ..at(20.0, 13.0)
    };
    tools.drag(&mut doc, outside).unwrap();
    let lamp = &doc.map().grid().get(tile(1, 1)).unwrap().prefabs[0];
    assert_eq!(lamp.vars.get("pixel_x"), Some(&Constant::Float(10.0)));
    tools.release(&mut doc, outside).unwrap();
    assert_eq!(doc.undo_name(), Some("Move Instance"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn edit_atom_is_one_step_or_joins_a_live_edit() {
    let mut doc = doc();
    put(
        &mut doc,
        1,
        1,
        &["/obj/a", "/obj/b", "/turf/floor", "/area/hall"],
    );
    let before = doc.map().clone();
    let atom = AtomRef::at(doc.map(), tile(1, 1), 0).unwrap();
    edit_atom(&mut doc, &atom, "Move to Top", false, |p, i| {
        crate::tile_edit::move_atom(p, i, crate::tile_edit::MoveTo::Top)
    })
    .unwrap();
    assert_eq!(paths_at(&doc, 1, 1)[..2], ["/obj/b", "/obj/a"]);
    assert_eq!(doc.undo_name(), Some("Move to Top"));
    // The reference is stale now: nothing happens.
    let changes = edit_atom(&mut doc, &atom, "x", false, |p, _| p[1..].to_vec()).unwrap();
    assert!(changes.is_empty());

    let atom = AtomRef::at(doc.map(), tile(1, 1), 1).unwrap();
    for dir in [4.0, 8.0] {
        let atom = AtomRef::at(doc.map(), tile(1, 1), 1).unwrap();
        edit_atom(&mut doc, &atom, "Quick Edit: Dir", true, |p, i| {
            crate::tile_edit::set_atom_var(p, i, "dir", Constant::Float(dir), None)
        })
        .unwrap();
    }
    assert!(doc.is_editing());
    doc.commit();
    assert_eq!(doc.undo_name(), Some("Quick Edit: Dir"));
    doc.undo();
    assert_eq!(
        doc.map().grid().get(tile(1, 1)).unwrap().prefabs[1],
        atom.prefab
    );
    undo_to_setup(&mut doc, &before);
}

#[test]
fn an_atom_is_found_again_after_its_tile_changes() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/floor", "/area/hall"]);
    let lamp = AtomRef::at(doc.map(), tile(1, 1), 0).unwrap();
    assert_eq!(lamp.find_again(doc.map()), Some(lamp.clone()));

    // Something placed on top moves the lamp down one.
    put(
        &mut doc,
        1,
        1,
        &["/obj/chair", "/obj/lamp", "/turf/floor", "/area/hall"],
    );
    assert!(!lamp.is_current(doc.map()));
    assert_eq!(lamp.find_again(doc.map()).unwrap().index, 1);

    // Two lamps: which one it was can't be told.
    put(
        &mut doc,
        1,
        1,
        &[
            "/obj/lamp",
            "/obj/chair",
            "/obj/lamp",
            "/turf/floor",
            "/area/hall",
        ],
    );
    let moved = AtomRef {
        index: 3,
        ..lamp.clone()
    };
    assert_eq!(moved.find_again(doc.map()), None);

    // Gone.
    put(&mut doc, 1, 1, &["/turf/floor", "/area/hall"]);
    assert_eq!(lamp.find_again(doc.map()), None);
}

#[test]
fn held_tool_falls_back_to_the_chosen_one() {
    let mut choice = ToolChoice::new(Tool::Add);
    assert_eq!(choice.current(), Tool::Add);

    // Hold Pick, with key repeats, then release: Add again.
    choice.hold(Tool::Pick);
    choice.hold(Tool::Pick);
    assert_eq!(choice.current(), Tool::Pick);
    assert!(choice.is_held());
    assert_eq!(choice.chosen(), Tool::Add);
    choice.release();
    assert_eq!(choice.current(), Tool::Add);
    assert!(!choice.is_held());

    // Choosing a tool during a hold keeps it after the release.
    choice.hold(Tool::Pick);
    choice.choose(Tool::Fill);
    assert_eq!(choice.current(), Tool::Fill);
    choice.release();
    assert_eq!(choice.current(), Tool::Fill);

    // A release with no hold changes nothing.
    choice.release();
    assert_eq!(choice.current(), Tool::Fill);
}

#[test]
fn ghost_shows_where_add_and_fill_would_place() {
    let mut doc = doc();
    let mut env = Env::new(Some("/obj/lamp"));
    let tile = |x, y| Coord3::new(x, y, 1);

    // The hovered tile, for Add and Fill only.
    for tool in [Tool::Add, Tool::Fill] {
        assert_eq!(
            ToolState::new(tool).preview(&doc, env.at(2, 3)).ghost,
            [tile(2, 3)]
        );
    }
    for tool in [
        Tool::Select,
        Tool::Move,
        Tool::Pick,
        Tool::Delete,
        Tool::Replace,
    ] {
        assert!(
            ToolState::new(tool)
                .preview(&doc, env.at(2, 3))
                .ghost
                .is_empty()
        );
    }
    // Off the map, without a prefab, or with its type hidden: none.
    let tools = ToolState::new(Tool::Add);
    assert!(tools.preview(&doc, env.input(None, None)).ghost.is_empty());
    assert!(
        tools
            .preview(&doc, Env::new(None).at(2, 3))
            .ghost
            .is_empty()
    );
    env.visibility.set_hidden("/obj", true);
    assert!(tools.preview(&doc, env.at(2, 3)).ghost.is_empty());
    env.visibility.set_hidden("/obj", false);

    // While Add drags, tiles are placed on at once, so there is no ghost.
    let mut tools = ToolState::new(Tool::Add);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    assert!(tools.preview(&doc, env.at(1, 1)).ghost.is_empty());
    tools.release(&mut doc, env.at(1, 1)).unwrap();

    // While Fill drags: the rectangle, or its border with Ctrl.
    let mut tools = ToolState::new(Tool::Fill);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(3, 3)).unwrap();
    let mut ghost = tools.preview(&doc, env.at(3, 3)).ghost;
    ghost.sort_by_key(|c| (c.x, c.y));
    assert_eq!(ghost.len(), 9);
    env.mods.ctrl = true;
    let ghost = tools.preview(&doc, env.at(3, 3)).ghost;
    assert_eq!(ghost.len(), 8);
    assert!(!ghost.contains(&tile(2, 2)));
}

#[test]
fn shift_add_places_one_movable_where_the_mouse_is() {
    let mut doc = doc();
    let before = doc.map().clone();
    let mut env = Env::new(Some("/obj/lamp"));
    env.prefab
        .as_mut()
        .unwrap()
        .vars
        .insert("pixel_x".to_owned(), Constant::Float(4.0));
    env.mods.shift = true;
    // Tile (2,2) of the 3×3 map covers world x 32..64, y 32..64 (y downwards). The mouse is 12
    // pixels right of its centre and 13 above.
    fn at(env: &Env, x: i32, y: i32, world: Point) -> ToolInput<'_> {
        ToolInput {
            world: Some(world),
            ..env.at(x, y)
        }
    }
    let mouse = Point::new(60.0, 35.0);
    let mut tools = ToolState::new(Tool::Add);
    assert_eq!(
        tools.preview(&doc, at(&env, 2, 2, mouse)).ghost_offset,
        [12, 13]
    );

    tools.press(&mut doc, at(&env, 2, 2, mouse)).unwrap();
    // One atom per click: dragging on places nothing more.
    tools
        .drag(&mut doc, at(&env, 3, 2, Point::new(70.0, 40.0)))
        .unwrap();
    tools
        .release(&mut doc, at(&env, 3, 2, Point::new(70.0, 40.0)))
        .unwrap();
    let lamp = &doc.map().grid().get(Coord3::new(2, 2, 1)).unwrap().prefabs[0];
    assert_eq!(lamp.path, "/obj/lamp");
    // Its own pixel_x plus the mouse's offset.
    assert_eq!(lamp.vars.get("pixel_x"), Some(&Constant::Float(16.0)));
    assert_eq!(lamp.vars.get("pixel_y"), Some(&Constant::Float(13.0)));
    assert_eq!(paths_at(&doc, 3, 2), ["/turf/floor", "/area/hall"]);
    assert_eq!(doc.undo_name(), Some("Add Atoms"));
    assert_undo_restores(&mut doc, &before);

    // Turfs and areas ignore Shift: placed as usual, painting as the mouse drags.
    let env = Env {
        mods: env.mods,
        ..Env::new(Some("/turf/wall"))
    };
    let mut tools = ToolState::new(Tool::Add);
    assert_eq!(
        tools.preview(&doc, at(&env, 2, 2, mouse)).ghost_offset,
        [0, 0]
    );
    tools.press(&mut doc, at(&env, 2, 2, mouse)).unwrap();
    tools
        .drag(&mut doc, at(&env, 3, 2, Point::new(70.0, 40.0)))
        .unwrap();
    tools
        .release(&mut doc, at(&env, 3, 2, Point::new(70.0, 40.0)))
        .unwrap();
    for x in [2, 3] {
        let wall = &doc.map().grid().get(Coord3::new(x, 2, 1)).unwrap().prefabs[0];
        assert_eq!(wall, &Prefab::from_path("/turf/wall"));
    }
    assert_undo_restores(&mut doc, &before);
}

/// An input over tile (x, y) of a 3×3 map, `dx`, `dy` pixels from its centre (y up).
fn aim_at(env: &Env, x: i32, y: i32, dx: f32, dy: f32) -> ToolInput<'_> {
    let centre = |tiles: i32| (tiles as f32 + 0.5) * TILE_SIZE;
    let world = Point::new(centre(x - 1) + dx, centre(3 - y) - dy);
    ToolInput {
        world: Some(world),
        ..env.at(x, y)
    }
}

fn dir_of(doc: &Document, x: i32, y: i32) -> Option<f32> {
    let tile = doc.map().grid().get(Coord3::new(x, y, 1)).unwrap();
    match tile.prefabs[0].vars.get("dir") {
        Some(Constant::Float(dir)) => Some(*dir),
        _ => None,
    }
}

#[test]
fn four_dirs_are_picked_by_the_nearest_edge() {
    assert_eq!(dir_at(0.0, 10.0, 4), Some(1));
    assert_eq!(dir_at(3.0, -10.0, 4), Some(2));
    assert_eq!(dir_at(10.0, 9.0, 4), Some(4));
    assert_eq!(dir_at(-10.0, -9.0, 4), Some(8));
    assert_eq!(dir_at(9.0, 10.0, 4), Some(1));
    assert_eq!(dir_at(10.0, 10.0, 1), None);
}

#[test]
fn eight_dirs_are_picked_by_a_grid_with_a_free_centre() {
    let rows = [
        (12.0, [Some(9), Some(1), Some(5)]),
        (0.0, [Some(8), None, Some(4)]),
        (-12.0, [Some(10), Some(2), Some(6)]),
    ];
    for (y, dirs) in rows {
        for (x, dir) in [-12.0, 0.0, 12.0].into_iter().zip(dirs) {
            assert_eq!(dir_at(x, y, 8), dir, "at {x}, {y}");
        }
    }
    // Cells are thirds of the tile.
    assert_eq!(dir_at(5.0, -5.0, 8), None);
    assert_eq!(dir_at(6.0, -6.0, 8), Some(6));
}

#[test]
fn add_aims_with_the_toggle_or_ctrl() {
    for (aim, ctrl) in [(true, false), (false, true), (false, false)] {
        let mut doc = doc();
        let before = doc.map().clone();
        let mut env = Env::new(Some("/obj/lamp"));
        env.prefab_dirs = 4;
        env.aim = aim;
        env.mods.ctrl = ctrl;
        let mut tools = ToolState::new(Tool::Add);
        let input = aim_at(&env, 1, 1, 12.0, 1.0);
        let preview = tools.preview(&doc, input);
        let dir = (aim || ctrl).then_some(4.0);
        let ghost = preview.ghost_prefab.unwrap();
        assert_eq!(ghost.vars.contains_key("dir"), dir.is_some());
        tools.press(&mut doc, input).unwrap();
        tools.release(&mut doc, input).unwrap();
        assert_eq!(dir_of(&doc, 1, 1), dir);
        assert_undo_restores(&mut doc, &before);
    }
}

#[test]
fn an_add_drag_keeps_the_dir_aimed_at_the_press() {
    let mut doc = doc();
    let before = doc.map().clone();
    let mut env = Env::new(Some("/obj/lamp"));
    env.prefab_dirs = 4;
    env.aim = true;
    let mut tools = ToolState::new(Tool::Add);
    tools
        .press(&mut doc, aim_at(&env, 1, 1, 0.0, 12.0))
        .unwrap();
    // Entering the next tile by its west edge.
    let next = aim_at(&env, 2, 1, -15.0, 0.0);
    tools.drag(&mut doc, next).unwrap();
    tools.release(&mut doc, next).unwrap();
    assert_eq!(dir_of(&doc, 1, 1), Some(1.0));
    assert_eq!(dir_of(&doc, 2, 1), Some(1.0));
    assert_undo_restores(&mut doc, &before);
}

#[test]
fn aiming_combines_with_shift_and_alt() {
    let mut doc = doc();
    let mut env = Env::new(Some("/obj/lamp"));
    env.prefab_dirs = 4;
    let mut tools = ToolState::new(Tool::Add);
    let input = env.at(1, 1);
    tools.press(&mut doc, input).unwrap();
    tools.release(&mut doc, input).unwrap();
    let before = doc.map().clone();

    env.aim = true;
    env.mods.alt = true;
    env.mods.shift = true;
    let input = aim_at(&env, 1, 1, -12.0, 3.0);
    tools.press(&mut doc, input).unwrap();
    tools.release(&mut doc, input).unwrap();
    // Alt replaced the first lamp.
    assert_eq!(
        paths_at(&doc, 1, 1),
        ["/obj/lamp", "/turf/floor", "/area/hall"]
    );
    let lamp = &doc.map().grid().get(Coord3::new(1, 1, 1)).unwrap().prefabs[0];
    let var = |name| lamp.vars.get(name).cloned();
    assert_eq!(var("dir"), Some(Constant::Float(8.0)));
    assert_eq!(var("pixel_x"), Some(Constant::Float(-12.0)));
    assert_eq!(var("pixel_y"), Some(Constant::Float(3.0)));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn fill_does_not_aim() {
    let mut doc = doc();
    let mut env = Env::new(Some("/obj/lamp"));
    env.prefab_dirs = 4;
    env.aim = true;
    let mut tools = ToolState::new(Tool::Fill);
    let input = aim_at(&env, 1, 1, 12.0, 0.0);
    assert_eq!(tools.preview(&doc, input).ghost_prefab, env.prefab);
    tools.press(&mut doc, input).unwrap();
    tools.release(&mut doc, input).unwrap();
    assert_eq!(dir_of(&doc, 1, 1), None);
}

/// The focus for the focus tests: the bottom row, (1, 1) to (3, 1).
fn bottom_row() -> Option<Selection> {
    Some(Selection::rect(tile(1, 1), tile(3, 1)))
}

#[test]
fn add_fill_and_alt_delete_skip_tiles_outside_the_focus() {
    let mut doc = doc();
    let before = doc.map().clone();
    let mut env = Env::new(Some("/obj/lamp"));
    let mut tools = ToolState::new(Tool::Add);
    tools.set_focus(bottom_row());
    tools.press(&mut doc, env.at(1, 2)).unwrap();
    tools.drag(&mut doc, env.at(1, 1)).unwrap();
    tools.release(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(paths_at(&doc, 1, 2), ["/turf/floor", "/area/hall"]);
    assert_eq!(
        paths_at(&doc, 1, 1),
        ["/obj/lamp", "/turf/floor", "/area/hall"]
    );

    tools.set_tool(&mut doc, Tool::Fill);
    tools.press(&mut doc, env.at(2, 1)).unwrap();
    tools.drag(&mut doc, env.at(3, 3)).unwrap();
    // The ghost shows only what would be placed.
    let ghost = tools.preview(&doc, env.at(3, 3)).ghost;
    assert_eq!(ghost.len(), 2);
    tools.release(&mut doc, env.at(3, 3)).unwrap();
    assert_eq!(
        paths_at(&doc, 3, 1),
        ["/obj/lamp", "/turf/floor", "/area/hall"]
    );
    assert_eq!(paths_at(&doc, 3, 3), ["/turf/floor", "/area/hall"]);

    tools.set_tool(&mut doc, Tool::Delete);
    env.mods.alt = true;
    tools.press(&mut doc, env.at(2, 2)).unwrap();
    tools.drag(&mut doc, env.at(2, 1)).unwrap();
    tools.release(&mut doc, env.at(2, 1)).unwrap();
    assert_eq!(paths_at(&doc, 2, 2), ["/turf/floor", "/area/hall"]);
    assert_eq!(paths_at(&doc, 2, 1), ["/turf/space", "/area/space"]);
    assert_undo_restores(&mut doc, &before);

    // Without the focus, all of it may be edited again.
    tools.set_focus(None);
    assert!(tools.may_edit(tile(3, 3)));
}

#[test]
fn delete_replace_and_move_leave_atoms_outside_the_focus() {
    let mut doc = doc();
    put(&mut doc, 1, 2, &["/obj/lamp", "/turf/floor", "/area/hall"]);
    put(&mut doc, 1, 1, &["/obj/box", "/turf/floor", "/area/hall"]);
    let before = doc.map().clone();
    let env = Env::new(Some("/obj/table"));
    let outside = AtomRef::at(doc.map(), tile(1, 2), 0).unwrap();
    let inside = AtomRef::at(doc.map(), tile(1, 1), 0).unwrap();
    for tool in [Tool::Delete, Tool::Replace, Tool::Move] {
        let mut tools = ToolState::new(tool);
        tools.set_focus(bottom_row());
        tools
            .press(&mut doc, env.input(Some(tile(1, 2)), Some(&outside)))
            .unwrap();
        tools.drag(&mut doc, env.at(2, 1)).unwrap();
        tools.release(&mut doc, env.at(2, 1)).unwrap();
        assert_eq!(doc.map().grid(), before.grid(), "{tool:?}");
    }

    // An atom in focus isn't moved out of it.
    let mut tools = ToolState::new(Tool::Move);
    tools.set_focus(bottom_row());
    tools
        .press(&mut doc, env.input(Some(tile(1, 1)), Some(&inside)))
        .unwrap();
    tools.drag(&mut doc, env.at(1, 2)).unwrap();
    tools.drag(&mut doc, env.at(2, 3)).unwrap();
    tools.release(&mut doc, env.at(2, 3)).unwrap();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn paste_and_moving_the_selection_drop_what_lands_outside_the_focus() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/obj/lamp", "/turf/wall", "/area/hall"]);
    put(&mut doc, 2, 1, &["/obj/box", "/turf/wall", "/area/hall"]);
    let before = doc.map().clone();
    let env = Env::new(None);
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (2, 1));
    let clip = tools.copy(&doc, None, &env.visibility).unwrap();
    tools.set_focus(bottom_row());

    // Pasted at (2, 2): nothing lands in focus.
    tools
        .paste(&mut doc, &clip, tile(2, 2), &env.defaults)
        .unwrap();
    assert_eq!(doc.map().grid(), before.grid());
    // Pasted at (3, 1): (3, 1) is in focus, (4, 1) is off the map.
    tools
        .paste(&mut doc, &clip, tile(3, 1), &env.defaults)
        .unwrap();
    assert_eq!(
        paths_at(&doc, 3, 1),
        ["/obj/lamp", "/turf/wall", "/area/hall"]
    );
    assert_eq!(tools.selection().tiles().collect::<Vec<_>>(), [tile(3, 1)]);
    undo_to_setup(&mut doc, &before);

    // Moving (1, 1)..(2, 1) up a row: they are cleared, and what moves out is dropped.
    tools.deselect(&mut doc);
    select(&mut tools, &mut doc, &env, (1, 1), (2, 1));
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.drag(&mut doc, env.at(1, 2)).unwrap();
    tools.release(&mut doc, env.at(1, 2)).unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/space"]);
    assert_eq!(paths_at(&doc, 1, 2), ["/turf/floor", "/area/hall"]);
    undo_to_setup(&mut doc, &before);

    // Cut copies and deletes only what is in focus.
    tools.deselect(&mut doc);
    select(&mut tools, &mut doc, &env, (1, 1), (2, 1));
    tools.set_focus(Some(Selection::rect(tile(1, 1), tile(1, 1))));
    let (cut, _) = tools
        .cut(&mut doc, None, &env.visibility, &env.defaults)
        .unwrap();
    assert_eq!(cut.unwrap().len(), 1);
    assert_eq!(
        paths_at(&doc, 2, 1),
        ["/obj/box", "/turf/wall", "/area/hall"]
    );
    undo_to_setup(&mut doc, &before);
}

#[test]
fn flood_fill_places_on_joined_tiles_with_the_same_turfs() {
    let mut doc = doc();
    // A wall across the middle row but for (3, 2): the floor stays joined.
    put(&mut doc, 1, 2, &["/turf/wall", "/area/hall"]);
    put(&mut doc, 2, 2, &["/obj/lamp", "/turf/wall", "/area/hall"]);
    let before = doc.map().clone();
    let mut env = Env::new(Some("/turf/grass"));
    // Areas hidden: by turfs.
    env.visibility.toggle("/area");
    let mut tools = ToolState::new(Tool::FloodFill);
    let ghost = tools.preview(&doc, env.at(1, 1)).ghost;
    assert_eq!(ghost.len(), 7);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    tools.release(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/grass", "/area/hall"]);
    assert_eq!(paths_at(&doc, 3, 3), ["/turf/grass", "/area/hall"]);
    assert_eq!(
        paths_at(&doc, 2, 2),
        ["/obj/lamp", "/turf/wall", "/area/hall"]
    );
    assert_eq!(doc.undo_name(), Some("Flood Fill"));
    // The walls: the lamp doesn't matter.
    env.prefab = Some(Prefab::from_path("/obj/table"));
    tools.press(&mut doc, env.at(1, 2)).unwrap();
    assert_eq!(
        paths_at(&doc, 1, 2),
        ["/obj/table", "/turf/wall", "/area/hall"]
    );
    assert_eq!(
        paths_at(&doc, 2, 2),
        ["/obj/lamp", "/obj/table", "/turf/wall", "/area/hall"]
    );
    undo_to_setup(&mut doc, &before);
}

#[test]
fn flood_fill_goes_by_area_while_areas_are_shown() {
    let mut doc = doc();
    put(&mut doc, 1, 1, &["/turf/wall", "/area/hall"]);
    put(&mut doc, 3, 3, &["/turf/floor", "/area/office"]);
    let before = doc.map().clone();
    let env = Env::new(Some("/area/bar"));
    let mut tools = ToolState::new(Tool::FloodFill);
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    assert_eq!(paths_at(&doc, 1, 1), ["/turf/wall", "/area/bar"]);
    assert_eq!(paths_at(&doc, 2, 3), ["/turf/floor", "/area/bar"]);
    assert_eq!(paths_at(&doc, 3, 3), ["/turf/floor", "/area/office"]);
    undo_to_setup(&mut doc, &before);
}

#[test]
fn flood_fill_stays_in_the_selection_and_the_focus() {
    let mut doc = doc();
    let before = doc.map().clone();
    let mut env = Env::new(Some("/obj/lamp"));
    env.visibility.toggle("/area");
    let mut tools = ToolState::new(Tool::Select);
    select(&mut tools, &mut doc, &env, (1, 1), (2, 2));
    tools.set_tool(&mut doc, Tool::FloodFill);
    assert_eq!(tools.selection().len(), 4);
    tools.set_focus(bottom_row());
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    let lamps = |doc: &Document| {
        (doc.map().grid().iter())
            .filter(|(_, t)| t.prefabs[0].path == "/obj/lamp")
            .count()
    };
    // The selection and the focus share (1, 1) and (2, 1).
    assert_eq!(lamps(&doc), 2);
    // Outside the focus, nothing.
    tools.press(&mut doc, env.at(1, 2)).unwrap();
    assert_eq!(lamps(&doc), 2);
    assert_undo_restores(&mut doc, &before);
    // Back to Select, the selection is still there; to any other tool, it is gone.
    tools.set_tool(&mut doc, Tool::Select);
    assert_eq!(tools.selection().len(), 4);
    tools.set_tool(&mut doc, Tool::Add);
    assert!(tools.selection().is_empty());
}

#[test]
fn circle_places_an_ellipse_inside_the_map_and_the_focus() {
    let mut doc = Document::new(GridMap::new(
        Coord3::new(9, 9, 1),
        prefabs(&["/turf/floor", "/area/hall"]),
    ));
    let before = doc.map().clone();
    let mut env = Env::new(Some("/turf/wall"));
    env.ellipse = Ellipse {
        width: 5,
        height: 5,
        band: 1,
    };
    let mut tools = ToolState::new(Tool::Circle);
    let walls = |doc: &Document| {
        (doc.map().grid().iter())
            .filter(|(_, t)| t.prefabs[0].path == "/turf/wall")
            .count()
    };
    assert_eq!(tools.preview(&doc, env.at(5, 5)).ghost.len(), 16);
    tools.press(&mut doc, env.at(5, 5)).unwrap();
    tools.release(&mut doc, env.at(5, 5)).unwrap();
    assert_eq!(walls(&doc), 16);
    assert_eq!(paths_at(&doc, 5, 5), ["/turf/floor", "/area/hall"]);
    assert_eq!(paths_at(&doc, 5, 7), ["/turf/wall", "/area/hall"]);
    assert_eq!(doc.undo_name(), Some("Circle"));
    doc.undo();
    // At the corner, only the part on the map.
    tools.press(&mut doc, env.at(1, 1)).unwrap();
    assert!(walls(&doc) > 0 && walls(&doc) < 16);
    doc.undo();
    // In focus only.
    tools.set_focus(Some(Selection::rect(tile(1, 1), tile(9, 5))));
    tools.press(&mut doc, env.at(5, 5)).unwrap();
    assert!((doc.map().grid().iter()).all(|(c, t)| c.y <= 5 || t.prefabs[0].path != "/turf/wall"));
    assert_undo_restores(&mut doc, &before);
}
