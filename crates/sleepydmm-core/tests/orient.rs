//! Turning and flipping atoms, selections and maps, against a tiny codebase.

use std::path::Path;

use sleepydmm_core::Document;
use sleepydmm_core::env::{Environment, IconCache, MirrorDirs, Orient, PixelOffsets};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::orient::{Orientation, Pivot, Reorienter, orient_map, turn_tiles};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::tile_edit::TileDefaults;
use sleepydmm_core::tools::{Tool, ToolState};
use sleepydmm_core::view::Visibility;

const CODE: &str = r#"
/obj
/obj/chair
	icon = 'icons/four.dmi'
	icon_state = "a"
/obj/vending
	icon = 'icons/one.dmi'
	icon_state = "a"
/obj/flash
	icon = 'icons/one.dmi'
	icon_state = "a"
/obj/apc
	icon = 'icons/four.dmi'
	icon_state = "a"
/obj/apc/north
	dir = 1
	pixel_y = 22
/obj/apc/east
	dir = 4
	pixel_x = 12
/obj/apc/south
	pixel_y = -8
/obj/apc/west
	dir = 8
	pixel_x = -12
/obj/sign
	icon = 'icons/one.dmi'
/obj/sign/north
	pixel_y = 32
/obj/flag
	icon = 'icons/one.dmi'
/obj/flag/north
/obj/flag/south
/obj/flag/east
/obj/flag/west
/obj/light
	icon = 'icons/four.dmi'
	icon_state = "a"
/obj/cable
	icon = 'icons/one.dmi'
	icon_state = "0-1"
	var/d1
	var/d2
/obj/cable/green
/obj/cable/green/straight/north_south
	icon_state = "1-2"
/obj/cable/green/straight/east_west
	icon_state = "4-8"
/obj/cable/green/corner/north_east
	icon_state = "1-4"
/obj/cable/green/corner/south_east
	icon_state = "2-4"
/obj/valve
/obj/valve/digital
/obj/valve/mirrored
/obj/valve/mirrored/digital
/obj/decal
	icon = 'icons/four.dmi'
	var/blend_state
/obj/decal/corner
	blend_state = "corner"
/obj/big
	bound_width = 64
/obj/door
	var/width = 1
/obj/door/double
	width = 2
/turf/floor
/turf/stairs
	icon = 'icons/four.dmi'
	icon_state = "a"
/area/a
"#;

/// A one-row sheet with one state of `dirs` directions.
fn write_dmi(path: &Path, dirs: usize) {
    let description = format!(
        "# BEGIN DMI\nversion = 4.0\n\twidth = 32\n\theight = 32\nstate = \"a\"\n\tdirs = {dirs}\n\tframes = 1\n# END DMI\n"
    );
    let width = 32 * dirs;
    let pixels = vec![255u8; width * 32 * 4];
    let mut encoder = lodepng::Encoder::new();
    encoder
        .info_png_mut()
        .add_text("Description", &description)
        .unwrap();
    let bytes = encoder.encode(&pixels, width, 32).unwrap();
    std::fs::write(path, bytes).unwrap();
}

struct Fixture {
    _dir: tempfile::TempDir,
    env: Environment,
    icons: IconCache,
    rules: Orient,
    offsets: Vec<PixelOffsets>,
}

impl Fixture {
    fn reorienter(&mut self) -> Reorienter<'_> {
        Reorienter::new(&self.env, &self.rules, &self.offsets, &mut self.icons)
    }

    /// One atom turned, and what was noted.
    fn turn(&mut self, prefab: &Prefab, orientation: Orientation) -> (Prefab, Vec<String>) {
        let mut reorienter = self.reorienter();
        let turned = reorienter.atom(prefab, orientation);
        let report = reorienter.take_notes().into_keys().collect();
        (turned, report)
    }
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("test.dme"), "#include \"code.dm\"\n").unwrap();
    std::fs::write(dir.path().join("code.dm"), CODE).unwrap();
    std::fs::create_dir(dir.path().join("icons")).unwrap();
    write_dmi(&dir.path().join("icons/one.dmi"), 1);
    write_dmi(&dir.path().join("icons/four.dmi"), 4);
    let env = Environment::load(&dir.path().join("test.dme")).unwrap();
    let icons = IconCache::new(env.root_dir());
    let rules = Orient {
        cables: vec!["/obj/cable".to_owned()],
        tile_count_vars: vec!["width".to_owned()],
        mirror_pairs: vec![["/obj/valve".to_owned(), "/obj/valve/mirrored".to_owned()]],
        mirror_dirs: vec![MirrorDirs {
            types: vec!["/obj/decal".to_owned()],
            when: [("blend_state".to_owned(), "corner".to_owned())].into(),
            dirs: [
                ("north", "east"),
                ("east", "north"),
                ("south", "west"),
                ("west", "south"),
                ("southeast", "northwest"),
                ("northwest", "southeast"),
                ("northeast", "northeast"),
                ("southwest", "southwest"),
            ]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .into(),
        }],
    };
    let offsets = vec![PixelOffsets {
        types: vec!["/obj/light".to_owned()],
        offsets: [
            ("north", [0, 22]),
            ("east", [12, 0]),
            ("south", [0, -2]),
            ("west", [-12, 0]),
        ]
        .map(|(d, o)| (d.to_owned(), o))
        .into(),
    }];
    Fixture {
        _dir: dir,
        env,
        icons,
        rules,
        offsets,
    }
}

fn atom(path: &str, vars: &[(&str, Constant)]) -> Prefab {
    let mut prefab = Prefab::from_path(path);
    for (name, value) in vars {
        prefab.vars.insert((*name).to_owned(), value.clone());
    }
    prefab
}

fn num(n: i32) -> Constant {
    Constant::Float(n as f32)
}

fn text(s: &str) -> Constant {
    Constant::String(s.into())
}

const CW: Orientation = Orientation::CLOCKWISE;
const ACW: Orientation = Orientation::ANTICLOCKWISE;
const FLIP: Orientation = Orientation::FLIP_HORIZONTAL;

#[test]
fn orientations_combine_and_undo() {
    for o in Orientation::ALL {
        assert_eq!(o.then(o.inverse()), Orientation::IDENTITY, "{o:?}");
        for p in Orientation::ALL {
            // Combining is applying one after the other.
            assert_eq!(o.then(p).vector(3, 1), {
                let (x, y) = o.vector(3, 1);
                p.vector(x, y)
            });
        }
    }
    assert_eq!(CW.then(CW).then(CW).then(CW), Orientation::IDENTITY);
    assert_eq!(FLIP.then(FLIP), Orientation::IDENTITY);
    assert_eq!(
        FLIP.then(Orientation::HALF_TURN),
        Orientation::FLIP_VERTICAL
    );
    assert_eq!(CW.inverse(), ACW);
}

#[test]
fn dirs_vectors_and_cells_turn() {
    assert_eq!(CW.dir(1), 4);
    assert_eq!(CW.dir(5), 6); // north east to south east
    assert_eq!(ACW.dir(4), 1);
    assert_eq!(FLIP.dir(4), 8);
    assert_eq!(FLIP.dir(9), 5);
    assert_eq!(Orientation::FLIP_VERTICAL.dir(1), 2);
    assert_eq!(CW.dir(0), 0);
    assert_eq!(CW.dir(16), 16); // up
    assert_eq!(CW.dir(16 | 1), 16 | 4);
    // Pixel offsets: y is up.
    assert_eq!(CW.vector(0, 22), (22, 0));
    assert_eq!(FLIP.vector(5, 3), (-5, 3));
    // A 3 × 2 box turned clockwise is 2 × 3; its top left cell goes to the top right.
    assert_eq!(CW.size(3, 2), (2, 3));
    assert_eq!(CW.cell((0, 1), (3, 2)), (1, 2));
    assert_eq!(CW.cell((2, 0), (3, 2)), (0, 0));
    assert_eq!(FLIP.cell((0, 1), (3, 2)), (2, 1));
}

#[test]
fn tiles_turn_about_their_centre_and_back() {
    let row: Vec<Coord3> = (3..=5).map(|x| Coord3::new(x, 4, 1)).collect();
    let pivot = Pivot::of(row.iter().copied()).unwrap();
    let turned = turn_tiles(&row, CW, pivot);
    assert_eq!(
        turned,
        vec![
            Coord3::new(4, 5, 1),
            Coord3::new(4, 4, 1),
            Coord3::new(4, 3, 1)
        ]
    );
    assert_eq!(turn_tiles(&turned, ACW, pivot), row);
    // An even by odd box: its centre is between tiles, and the same pivot brings it back.
    let block: Vec<Coord3> = [
        (1, 1),
        (2, 1),
        (3, 1),
        (4, 1),
        (1, 2),
        (2, 2),
        (3, 2),
        (4, 2),
    ]
    .map(|(x, y)| Coord3::new(x + 5, y + 5, 1))
    .into();
    let pivot = Pivot::of(block.iter().copied()).unwrap();
    let mut tiles = block.clone();
    for _ in 0..4 {
        tiles = turn_tiles(&tiles, CW, pivot);
    }
    assert_eq!(tiles, block);
    let back = turn_tiles(&turn_tiles(&block, CW, pivot), ACW, pivot);
    assert_eq!(back, block);
}

#[test]
fn dirs_turn_where_they_show_or_are_set() {
    let mut f = fixture();
    // A chair facing north faces east.
    let chair = atom("/obj/chair", &[("dir", num(1))]);
    assert_eq!(f.turn(&chair, CW).0, atom("/obj/chair", &[("dir", num(4))]));
    // Facing its type's south, it faces west: the var is set.
    let (turned, _) = f.turn(&Prefab::from_path("/obj/chair"), CW);
    assert_eq!(turned, atom("/obj/chair", &[("dir", num(8))]));
    // Back to south, the var goes.
    let (turned, _) = f.turn(&atom("/obj/chair", &[("dir", num(4))]), CW);
    assert_eq!(turned, Prefab::from_path("/obj/chair"));
    // A sprite with one dir isn't turned, unless the map sets its dir.
    let vending = Prefab::from_path("/obj/vending");
    assert_eq!(f.turn(&vending, CW).0, vending);
    // Then it stays set, even at its type's dir, so the next turn turns it too.
    let vending = atom("/obj/vending", &[("dir", num(4))]);
    let (turned, _) = f.turn(&vending, CW);
    assert_eq!(turned, atom("/obj/vending", &[("dir", num(2))]));
    assert_eq!(
        f.turn(&turned, CW).0,
        atom("/obj/vending", &[("dir", num(8))])
    );
    // Dirs that aren't a direction stay.
    let odd = atom("/obj/chair", &[("dir", num(7))]);
    assert_eq!(f.turn(&odd, CW).0, odd);
    // Turfs too; areas never.
    let stairs = atom("/turf/stairs", &[("dir", num(1))]);
    assert_eq!(f.turn(&stairs, FLIP).0, stairs);
    assert_eq!(
        f.turn(&stairs, CW).0,
        atom("/turf/stairs", &[("dir", num(4))])
    );
    let area = atom("/area/a", &[("dir", num(1))]);
    assert_eq!(f.turn(&area, CW).0, area);
}

#[test]
fn pixel_offsets_turn() {
    let mut f = fixture();
    let flash = atom("/obj/flash", &[("pixel_x", num(5)), ("pixel_y", num(3))]);
    let (turned, _) = f.turn(&flash, CW);
    assert_eq!(
        turned,
        atom("/obj/flash", &[("pixel_x", num(3)), ("pixel_y", num(-5))])
    );
    // Only what changes is written: pixel_x stays 0 and isn't added.
    let flash = atom("/obj/flash", &[("pixel_y", num(3))]);
    assert_eq!(
        f.turn(&flash, Orientation::HALF_TURN).0,
        atom("/obj/flash", &[("pixel_y", num(-3))])
    );
    assert_eq!(f.turn(&flash, FLIP).0, flash);
    // A light at its north offset gets its east one, not 22 to the east.
    let light = atom("/obj/light", &[("dir", num(1)), ("pixel_y", num(22))]);
    let (turned, _) = f.turn(&light, CW);
    assert_eq!(
        turned,
        atom("/obj/light", &[("dir", num(4)), ("pixel_x", num(12))])
    );
    // Another offset stays: the game replaces it anyway.
    let light = atom("/obj/light", &[("dir", num(1)), ("pixel_y", num(10))]);
    let (turned, _) = f.turn(&light, CW);
    assert_eq!(
        turned,
        atom("/obj/light", &[("dir", num(4)), ("pixel_y", num(10))])
    );
}

#[test]
fn types_named_by_a_dir_become_their_siblings() {
    let mut f = fixture();
    let apc = Prefab::from_path("/obj/apc/north");
    assert_eq!(f.turn(&apc, CW).0, Prefab::from_path("/obj/apc/east"));
    assert_eq!(f.turn(&apc, ACW).0, Prefab::from_path("/obj/apc/west"));
    assert_eq!(f.turn(&apc, FLIP).0, apc);
    // Vars repeating the old type's go; other vars stay.
    let apc = atom(
        "/obj/apc/north",
        &[("name", text("x")), ("dir", num(1)), ("pixel_y", num(22))],
    );
    assert_eq!(
        f.turn(&apc, CW).0,
        atom("/obj/apc/east", &[("name", text("x"))])
    );
    // An offset of its own turns.
    let apc = atom("/obj/apc/north", &[("pixel_x", num(3))]);
    let (turned, _) = f.turn(&apc, CW);
    assert_eq!(
        turned,
        atom(
            "/obj/apc/east",
            &[("pixel_x", num(22)), ("pixel_y", num(-3))]
        )
    );
    // Without a sibling, it turns as any atom, and is noted.
    let sign = Prefab::from_path("/obj/sign/north");
    let (turned, report) = f.turn(&sign, CW);
    assert_eq!(
        turned,
        atom(
            "/obj/sign/north",
            &[("pixel_x", num(32)), ("pixel_y", num(0))]
        )
    );
    assert_eq!(report, ["/obj/sign/north: no /obj/sign/south"]);
    // Types that don't set their dir by their name: the dir set on the map turns, and stays set
    // (their sprite shows one dir), so four turns come back.
    let flag = atom("/obj/flag/east", &[("dir", num(4)), ("pixel_x", num(32))]);
    let (turned, _) = f.turn(&flag, CW);
    assert_eq!(
        turned,
        atom(
            "/obj/flag/south",
            &[("dir", num(2)), ("pixel_x", num(0)), ("pixel_y", num(-32))]
        )
        .without("pixel_x")
    );
    let mut back = turned;
    for _ in 0..3 {
        back = f.turn(&back, CW).0;
    }
    assert_eq!(back, flag);
}

trait Without {
    fn without(self, var: &str) -> Self;
}

impl Without for Prefab {
    fn without(mut self, var: &str) -> Prefab {
        self.vars.shift_remove(var);
        self
    }
}

#[test]
fn cables_turn_their_ends() {
    let mut f = fixture();
    // A named cable becomes the one with the new ends.
    let cable = Prefab::from_path("/obj/cable/green/straight/north_south");
    assert_eq!(
        f.turn(&cable, CW).0,
        Prefab::from_path("/obj/cable/green/straight/east_west")
    );
    assert_eq!(f.turn(&cable, FLIP).0, cable);
    let corner = Prefab::from_path("/obj/cable/green/corner/north_east");
    assert_eq!(
        f.turn(&corner, CW).0,
        Prefab::from_path("/obj/cable/green/corner/south_east")
    );
    // No type with those ends: the state is set.
    assert_eq!(
        f.turn(&corner, FLIP).0,
        atom(
            "/obj/cable/green/corner/north_east",
            &[("icon_state", text("1-8"))]
        )
    );
    // A cable whose state the map sets keeps its type; the ends come in order. `d1` and `d2`
    // (which the game works out from the state) turn as they are.
    let cable = atom(
        "/obj/cable/green",
        &[("icon_state", text("1-4")), ("d1", num(1)), ("d2", num(4))],
    );
    let expected = atom(
        "/obj/cable/green",
        &[("icon_state", text("2-4")), ("d1", num(4)), ("d2", num(2))],
    );
    assert_eq!(f.turn(&cable, CW).0, expected);
    // A knot keeps its middle, and its dir isn't touched.
    let knot = atom("/obj/cable/green", &[("icon_state", text("0-1"))]);
    assert_eq!(
        f.turn(&knot, CW).0,
        atom("/obj/cable/green", &[("icon_state", text("0-4"))])
    );
    // Back to its type's state, the var goes; the colour type isn't named by its ends, so it
    // stays.
    let knot = atom("/obj/cable/green", &[("icon_state", text("0-8"))]);
    assert_eq!(f.turn(&knot, CW).0, Prefab::from_path("/obj/cable/green"));
    assert_eq!(
        f.turn(&Prefab::from_path("/obj/cable/green"), CW).0,
        atom("/obj/cable/green", &[("icon_state", text("0-4"))])
    );
    // Ends that aren't directions (up and down) stay, spelled as they were.
    let up = atom("/obj/cable/green", &[("icon_state", text("12-0"))]);
    assert_eq!(f.turn(&up, CW).0, up);
}

#[test]
fn mirrors_swap_pairs_and_use_dir_tables() {
    let mut f = fixture();
    let valve = atom("/obj/valve/digital", &[("dir", num(4))]);
    let (mirrored, _) = f.turn(&valve, FLIP);
    assert_eq!(
        mirrored,
        atom("/obj/valve/mirrored/digital", &[("dir", num(8))])
    );
    assert_eq!(f.turn(&mirrored, FLIP).0, valve);
    // It has no sprite to show its dir, so the dir stays set at its type's south.
    assert_eq!(
        f.turn(&valve, CW).0,
        atom("/obj/valve/digital", &[("dir", num(2))])
    );
    // A corner decal's dir names a quarter of the tile.
    let decal = |dir: i32| atom("/obj/decal/corner", &[("dir", num(dir))]);
    assert_eq!(f.turn(&decal(1), FLIP).0, decal(4));
    assert_eq!(f.turn(&decal(6), FLIP).0, decal(9));
    assert_eq!(f.turn(&decal(5), FLIP).0, decal(5));
    // Turning is as for any dir; a vertical flip is a mirror and a half turn.
    assert_eq!(f.turn(&decal(1), CW).0, decal(4));
    assert_eq!(f.turn(&decal(1), Orientation::FLIP_VERTICAL).0, decal(8));
    // Without the var the table is for, the dir mirrors as a direction.
    let other = atom("/obj/decal", &[("dir", num(1))]);
    assert_eq!(f.turn(&other, FLIP).0, other);
}

#[test]
fn atoms_larger_than_a_tile_are_noted() {
    let mut f = fixture();
    let (_, report) = f.turn(&Prefab::from_path("/obj/big"), CW);
    assert_eq!(report, ["/obj/big covers more than its tile"]);
    let (_, report) = f.turn(&Prefab::from_path("/obj/door/double"), CW);
    assert_eq!(report, ["/obj/door/double covers more than its tile"]);
    let (_, report) = f.turn(&Prefab::from_path("/obj/door"), CW);
    assert!(report.is_empty());
    let (_, report) = f.turn(&Prefab::from_path("/obj/big"), Orientation::IDENTITY);
    assert!(report.is_empty());
}

fn tile(objs: &[Prefab]) -> Vec<Prefab> {
    let mut prefabs = objs.to_vec();
    prefabs.push(Prefab::from_path("/turf/floor"));
    prefabs.push(Prefab::from_path("/area/a"));
    prefabs
}

fn chair(dir: i32) -> Prefab {
    atom("/obj/chair", &[("dir", num(dir))])
}

#[test]
fn whole_maps_turn_and_undo() {
    let mut f = fixture();
    // 3 × 2: a chair facing north in the top left corner.
    let mut map = GridMap::new(Coord3::new(3, 2, 1), tile(&[]));
    map.apply(Transaction::from_iter([sleepydmm_core::map::Op::SetTile {
        coord: Coord3::new(1, 2, 1),
        prefabs: tile(&[chair(1)]),
    }]))
    .unwrap();
    let original = map.clone();
    let mut doc = Document::new(map);
    let (tx, _) = orient_map(doc.map(), CW, &mut f.reorienter());
    doc.apply("Rotate", tx).unwrap();
    // Now 2 × 3, the chair in the top right corner, facing east.
    assert_eq!(doc.map().size(), Coord3::new(2, 3, 1));
    let at = |doc: &Document, x, y| {
        doc.map()
            .grid()
            .get(Coord3::new(x, y, 1))
            .unwrap()
            .prefabs
            .clone()
    };
    assert_eq!(at(&doc, 2, 3), tile(&[chair(4)]));
    assert_eq!(at(&doc, 1, 3), tile(&[]));
    // Three more turns bring it back.
    for _ in 0..3 {
        let (tx, _) = orient_map(doc.map(), CW, &mut f.reorienter());
        doc.apply("Rotate", tx).unwrap();
    }
    assert_eq!(doc.map().grid(), original.grid());
    for _ in 0..4 {
        doc.undo();
    }
    assert_eq!(doc.map().grid(), original.grid());
}

#[test]
fn selections_turn_float_and_undo() {
    let mut f = fixture();
    // A 5 × 5 map with a row of three chairs facing north in the middle, and a table above the
    // middle one.
    let mut map = GridMap::new(Coord3::new(5, 5, 1), tile(&[]));
    let mut tx = Transaction::new();
    for x in 2..=4 {
        tx.set_tile(Coord3::new(x, 3, 1), tile(&[chair(1)]));
    }
    tx.set_tile(
        Coord3::new(3, 4, 1),
        tile(&[Prefab::from_path("/obj/flash")]),
    );
    map.apply(tx).unwrap();
    let original = map.clone();
    let mut doc = Document::new(map);
    let mut tools = ToolState::new(Tool::Select);
    tools.select(
        &mut doc,
        Selection::rect(Coord3::new(2, 3, 1), Coord3::new(4, 3, 1)),
    );
    let (visibility, defaults) = (Visibility::default(), TileDefaults::default());
    let mut turn = |tools: &mut ToolState, doc: &mut Document, o| {
        let mut reorienter = f.reorienter();
        tools
            .orient_selection(doc, o, &mut reorienter, &visibility, &defaults)
            .unwrap()
    };
    assert!(turn(&mut tools, &mut doc, CW).is_some());
    // A column, facing east; the flash it landed on is kept under it.
    let at = |doc: &Document, x, y| {
        doc.map()
            .grid()
            .get(Coord3::new(x, y, 1))
            .unwrap()
            .prefabs
            .clone()
    };
    for y in 2..=4 {
        assert_eq!(at(&doc, 3, y), tile(&[chair(4)]), "y {y}");
    }
    // The tiles it left get the default turf and area, as when a selection is moved.
    let left = vec![Prefab::from_path("/turf"), Prefab::from_path("/area")];
    assert_eq!(at(&doc, 2, 3), left);
    assert_eq!(at(&doc, 4, 3), left);
    let column = Selection::rect(Coord3::new(3, 2, 1), Coord3::new(3, 4, 1));
    assert_eq!(tools.selection(), &column);
    // Back: the flash comes back, as does the map.
    turn(&mut tools, &mut doc, ACW).unwrap();
    assert_eq!(doc.map().grid(), original.grid());
    // Undo goes back a step at a time.
    doc.undo();
    assert_eq!(at(&doc, 3, 4), tile(&[chair(4)]));
    doc.undo();
    assert_eq!(doc.map().grid(), original.grid());
    // It doesn't turn off the map.
    tools.select(
        &mut doc,
        Selection::rect(Coord3::new(1, 1, 1), Coord3::new(5, 1, 1)),
    );
    assert!(turn(&mut tools, &mut doc, CW).is_none());
    assert_eq!(doc.map().grid(), original.grid());
}

#[test]
fn without_a_selection_the_hovered_tile_turns_in_place() {
    let mut f = fixture();
    let mut map = GridMap::new(Coord3::new(3, 3, 1), tile(&[]));
    let big = Prefab::from_path("/obj/big");
    map.apply(Transaction::from_iter([sleepydmm_core::map::Op::SetTile {
        coord: Coord3::new(2, 2, 1),
        prefabs: tile(&[chair(1), big.clone()]),
    }]))
    .unwrap();
    let original = map.clone();
    let mut doc = Document::new(map);
    let mut tools = ToolState::new(Tool::Add);
    // Hidden atoms don't turn.
    let mut visibility = Visibility::default();
    visibility.set_hidden("/obj/big", true);
    let at = Some(Coord3::new(2, 2, 1));
    let mut reorienter = f.reorienter();
    let (_, report) = tools
        .orient(
            &mut doc,
            at,
            CW,
            &mut reorienter,
            &visibility,
            &TileDefaults::default(),
        )
        .unwrap()
        .unwrap();
    let turned = &doc.map().grid().get(Coord3::new(2, 2, 1)).unwrap().prefabs;
    assert_eq!(*turned, tile(&[chair(4), big]));
    assert!(report.is_empty());
    doc.undo();
    assert_eq!(doc.map().grid(), original.grid());
    // Shown, the big atom is reported where it is.
    let (_, report) = tools
        .orient(
            &mut doc,
            at,
            CW,
            &mut reorienter,
            &Visibility::default(),
            &TileDefaults::default(),
        )
        .unwrap()
        .unwrap();
    let places: Vec<_> = report.check.into_iter().collect();
    assert_eq!(
        places,
        [(
            "/obj/big covers more than its tile".to_owned(),
            vec![Coord3::new(2, 2, 1)]
        )]
    );
}
