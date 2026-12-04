use super::*;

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
}

impl Env {
    fn new(prefab: Option<&str>) -> Env {
        Env {
            visibility: Visibility::new(),
            defaults: defaults(),
            prefab: prefab.map(Prefab::from_path),
            mods: ToolMods::default(),
        }
    }

    fn at(&self, x: i32, y: i32) -> ToolInput<'_> {
        self.input(Some(Coord3::new(x, y, 1)), None)
    }

    fn input<'a>(&'a self, tile: Option<Coord3>, atom: Option<&'a AtomRef>) -> ToolInput<'a> {
        ToolInput {
            tile,
            atom,
            prefab: self.prefab.as_ref(),
            mods: self.mods,
            visibility: &self.visibility,
            defaults: &self.defaults,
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
        tools.preview(env.at(2, 2)).area,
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
        tools.preview(env.at(2, 1)).tiles.len(),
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
    let preview =
        |tool, env: &Env| ToolState::new(tool).preview(env.input(Some(atom.coord), Some(&atom)));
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
