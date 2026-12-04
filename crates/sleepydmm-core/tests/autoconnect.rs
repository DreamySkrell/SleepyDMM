//! Autopipe and autowire against a tiny codebase.

use std::collections::BTreeSet;

use sleepydmm_core::Document;
use sleepydmm_core::autoconnect::{
    Outcome, PipeSkip, Problem, Scope, autopipe, autowire, cable_markers, pipe_families,
};
use sleepydmm_core::env::{CodebaseConfig, Environment};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::view::{AtomFilter, Visibility};

const CODE: &str = r#"
/obj/atmos
	dir = 2
	var/connect = 1
/obj/atmos/pipe
/obj/atmos/pipe/simple/hidden
/obj/atmos/pipe/simple/hidden/supply
	connect = 2
/obj/atmos/pipe/simple/hidden/red
/obj/atmos/pipe/simple/hidden/universal
	connect = 7
/obj/atmos/pipe/manifold/hidden
/obj/atmos/pipe/manifold/hidden/supply
	connect = 2
/obj/atmos/pipe/manifold/hidden/red
/obj/atmos/pipe/manifold4w/hidden
/obj/atmos/pipe/manifold4w/hidden/supply
	connect = 2
/obj/atmos/pipe/manifold4w/hidden/red
/obj/atmos/pipe/manifold4w/hidden/lonely
/obj/atmos/vent
	connect = 3
/obj/atmos/scrubber
	connect = 5
/obj/atmos/pump
	connect = 2
/obj/atmos/tee
	connect = 2
/obj/atmos/tee/mirrored
/obj/atmos/zpipe
	connect = 2
/obj/atmos/omni
	connect = 2
	var/north = 0
	var/south = 0
	var/east = 0
	var/west = 0
/obj/meter

/obj/cable
	icon_state = "0-1"
	color = "red"
/obj/cable/red
/obj/cable/red/autowire
	icon_state = "autowire"
/obj/cable/red/knot
	icon_state = "0-1"
/obj/cable/red/knot/north
/obj/cable/red/knot/south
	icon_state = "0-2"
/obj/cable/red/knot/east
	icon_state = "0-4"
/obj/cable/red/knot/west
	icon_state = "0-8"
/obj/cable/red/straight
	icon_state = "1-2"
/obj/cable/red/straight/north_south
/obj/cable/red/straight/east_west
	icon_state = "4-8"
/obj/cable/red/corner/north_east
	icon_state = "1-4"
/obj/cable/red/corner/north_west
	icon_state = "1-8"
/obj/cable/red/corner/south_east
	icon_state = "2-4"
/obj/cable/red/corner/south_west
	icon_state = "2-8"
/obj/cable/green
	color = "green"
/obj/cable/green/autowire
	icon_state = "autowire"
"#;

const CONFIG: &str = r#"
version = 1
name = "Test"
dme = "test.dme"

[autopipe]
simple = "/obj/atmos/pipe/simple"
manifold = "/obj/atmos/pipe/manifold"
manifold4w = "/obj/atmos/pipe/manifold4w"
variants = ["hidden"]
families = ["", "supply", "red", "lonely"]
connect_var = "connect"

[[autopipe.ports]]
types = ["/obj/atmos/pipe/simple"]
shape = "segment"
[[autopipe.ports]]
types = ["/obj/atmos/pipe/manifold"]
shape = "manifold"
[[autopipe.ports]]
types = ["/obj/atmos/pipe/manifold4w"]
shape = "all"
[[autopipe.ports]]
types = ["/obj/atmos/vent", "/obj/atmos/scrubber"]
shape = "forward"
[[autopipe.ports]]
types = ["/obj/atmos/pump"]
shape = "axis"
[[autopipe.ports]]
types = ["/obj/atmos/tee"]
shape = "tee"
[[autopipe.ports]]
types = ["/obj/atmos/tee/mirrored"]
shape = "tee-mirrored"
[[autopipe.ports]]
types = ["/obj/atmos/zpipe"]
shape = "z-pipe"
[[autopipe.ports]]
types = ["/obj/atmos/omni"]
shape = "vars"
vars = ["north", "south", "east", "west"]

[autowire]
cable = "/obj/cable"
marker_state = "autowire"
"#;

const MARKER: &str = "/obj/atmos/pipe/manifold4w/hidden/supply";
const SIMPLE: &str = "/obj/atmos/pipe/simple/hidden/supply";
const MANIFOLD: &str = "/obj/atmos/pipe/manifold/hidden/supply";
const WIRE: &str = "/obj/cable/red/autowire";

struct Fixture {
    _dir: tempfile::TempDir,
    env: Environment,
    config: CodebaseConfig,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("test.dme"), "#include \"code.dm\"\n").unwrap();
    std::fs::write(dir.path().join("code.dm"), CODE).unwrap();
    let env = Environment::load(&dir.path().join("test.dme")).unwrap();
    let config = CodebaseConfig::parse(CONFIG, "test").unwrap();
    Fixture {
        _dir: dir,
        env,
        config,
    }
}

fn prefab(path: &str) -> Prefab {
    Prefab::from_path(path)
}

fn with_dir(path: &str, dir: i32) -> Prefab {
    with_var(path, "dir", Constant::Float(dir as f32))
}

fn with_var(path: &str, name: &str, value: Constant) -> Prefab {
    let mut prefab = prefab(path);
    prefab.vars.insert(name.to_owned(), value);
    prefab
}

/// A 3x3 map of floor with these atoms added, each at `(x, y)`.
fn map(atoms: &[(i32, i32, Prefab)]) -> GridMap {
    let floor = [prefab("/turf"), prefab("/area")];
    let mut map = GridMap::new(Coord3::new(3, 3, 1), floor.to_vec());
    let mut tx = Transaction::new();
    for y in 1..=3 {
        for x in 1..=3 {
            let mut prefabs: Vec<Prefab> = atoms
                .iter()
                .filter(|(ax, ay, _)| (*ax, *ay) == (x, y))
                .map(|(.., p)| p.clone())
                .collect();
            prefabs.extend(floor.clone());
            tx.set_tile(Coord3::new(x, y, 1), prefabs);
        }
    }
    map.apply(tx).unwrap();
    map
}

#[derive(Default)]
struct View {
    tiles: Option<Selection>,
    visibility: Visibility,
    atom_filter: AtomFilter,
    skip: PipeSkip,
    skip_wires: BTreeSet<String>,
}

impl View {
    fn scope(&self) -> Scope<'_> {
        Scope {
            tiles: self.tiles.as_ref(),
            visibility: &self.visibility,
            atom_filter: &self.atom_filter,
        }
    }
}

fn pipes(f: &Fixture, map: &GridMap, view: &View) -> Outcome {
    let config = f.config.autopipe.as_ref().unwrap();
    autopipe(map, &f.env, config, &view.scope(), &view.skip)
}

fn wires(f: &Fixture, map: &GridMap, view: &View) -> Outcome {
    let config = f.config.autowire.as_ref().unwrap();
    autowire(map, &f.env, config, &view.scope(), &view.skip_wires)
}

/// Applies an outcome, checks that undo restores the map, and returns the objs of `(x, y)`.
fn applied(map: GridMap, outcome: Outcome, x: i32, y: i32) -> Vec<Prefab> {
    let before = map.clone();
    let mut doc = Document::new(map);
    doc.apply("Auto", outcome.transaction).unwrap();
    let tile = doc.map().grid().get(Coord3::new(x, y, 1)).unwrap();
    let objs = tile
        .prefabs
        .iter()
        .filter(|p| p.path.starts_with("/obj"))
        .cloned()
        .collect();
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
    objs
}

/// What the marker in the middle becomes with these neighbours (N, S, E, W order of `at`).
fn middle(f: &Fixture, around: &[(i32, i32, Prefab)]) -> Prefab {
    let mut atoms = vec![(2, 2, prefab(MARKER))];
    atoms.extend_from_slice(around);
    let map = map(&atoms);
    let outcome = pipes(f, &map, &View::default());
    applied(map, outcome, 2, 2).remove(0)
}

/// Supply markers on these sides of the middle.
fn markers(sides: &str) -> Vec<(i32, i32, Prefab)> {
    sides
        .chars()
        .map(|side| match side {
            'n' => (2, 3, prefab(MARKER)),
            's' => (2, 1, prefab(MARKER)),
            'e' => (3, 2, prefab(MARKER)),
            'w' => (1, 2, prefab(MARKER)),
            _ => unreachable!(),
        })
        .collect()
}

#[test]
fn pipe_shapes_follow_the_connected_sides() {
    let f = fixture();
    // The type's dir is 2 (south), so that one is left unset.
    for (sides, path, dir) in [
        ("n", SIMPLE, None),
        ("s", SIMPLE, None),
        ("ns", SIMPLE, None),
        ("e", SIMPLE, Some(4)),
        ("ew", SIMPLE, Some(4)),
        ("ne", SIMPLE, Some(5)),
        ("se", SIMPLE, Some(6)),
        ("nw", SIMPLE, Some(9)),
        ("sw", SIMPLE, Some(10)),
        ("sew", MANIFOLD, Some(1)),
        ("new", MANIFOLD, None),
        ("nsw", MANIFOLD, Some(4)),
        ("nse", MANIFOLD, Some(8)),
        ("nsew", MARKER, None),
    ] {
        let expected = match dir {
            Some(dir) => with_dir(path, dir),
            None => prefab(path),
        };
        assert_eq!(middle(&f, &markers(sides)), expected, "{sides}");
    }
}

#[test]
fn a_marker_with_nothing_around_stays() {
    let f = fixture();
    let map = map(&[(2, 2, prefab(MARKER)), (2, 3, prefab("/obj/meter"))]);
    let outcome = pipes(&f, &map, &View::default());
    assert!(outcome.transaction.is_empty());
    assert_eq!(outcome.unresolved.len(), 1);
    assert_eq!(outcome.unresolved[0].problem, Problem::Unconnected);
}

#[test]
fn a_missing_type_is_reported() {
    let f = fixture();
    let lonely = "/obj/atmos/pipe/manifold4w/hidden/lonely";
    let map = map(&[(2, 2, prefab(lonely)), (2, 3, prefab(lonely))]);
    let outcome = pipes(&f, &map, &View::default());
    assert!(outcome.transaction.is_empty());
    assert!(matches!(
        outcome.unresolved[0].problem,
        Problem::MissingType(_)
    ));
}

/// Whether the marker connects east, to `east`, besides the marker north of it.
fn joins_east(f: &Fixture, east: Prefab) -> bool {
    let mut around = markers("n");
    around.push((3, 2, east));
    middle(f, &around) == with_dir(SIMPLE, 5)
}

#[test]
fn devices_connect_through_ports_facing_the_pipe() {
    let f = fixture();
    // East of the marker, so a port facing west (8) is needed.
    assert!(joins_east(&f, with_dir("/obj/atmos/vent", 8)));
    assert!(!joins_east(&f, with_dir("/obj/atmos/vent", 4)));
    assert!(!joins_east(&f, prefab("/obj/atmos/vent")));
    assert!(joins_east(&f, with_dir("/obj/atmos/pump", 4)));
    assert!(!joins_east(&f, with_dir("/obj/atmos/pump", 1)));
    // A tee facing north is open north, south and east; mirrored, north, south and west.
    assert!(!joins_east(&f, with_dir("/obj/atmos/tee", 1)));
    assert!(joins_east(&f, with_dir("/obj/atmos/tee", 2)));
    assert!(joins_east(&f, with_dir("/obj/atmos/tee/mirrored", 1)));
    assert!(joins_east(&f, with_dir("/obj/atmos/zpipe", 9)));
    assert!(!joins_east(&f, with_dir("/obj/atmos/zpipe", 5)));
    let omni = "/obj/atmos/omni";
    assert!(joins_east(&f, with_var(omni, "west", Constant::Float(1.0))));
    assert!(!joins_east(
        &f,
        with_var(omni, "east", Constant::Float(1.0))
    ));
    assert!(joins_east(
        &f,
        with_dir("/obj/atmos/pipe/simple/hidden/universal", 4)
    ));
    assert!(joins_east(
        &f,
        with_dir("/obj/atmos/pipe/manifold/hidden/supply", 4)
    ));
    assert!(!joins_east(
        &f,
        with_dir("/obj/atmos/pipe/manifold/hidden/supply", 8)
    ));
}

#[test]
fn only_shared_kinds_of_connection_join() {
    let f = fixture();
    // A scrubber (regular and scrubber) takes no supply pipe, however it faces.
    assert!(!joins_east(&f, with_dir("/obj/atmos/scrubber", 8)));
    assert!(!joins_east(
        &f,
        with_dir("/obj/atmos/pipe/simple/hidden/red", 4)
    ));
}

#[test]
fn markers_of_other_families_are_ignored() {
    let f = fixture();
    // The generic and red families share a kind of connection, but their markers stay apart.
    let generic = "/obj/atmos/pipe/manifold4w/hidden";
    let red = "/obj/atmos/pipe/manifold4w/hidden/red";
    let map = map(&[(2, 2, prefab(generic)), (2, 3, prefab(red))]);
    let outcome = pipes(&f, &map, &View::default());
    assert_eq!(outcome.unresolved.len(), 2);
}

#[test]
fn only_markers_in_scope_change_but_all_neighbours_count() {
    let f = fixture();
    let map = map(&[(1, 1, prefab(MARKER)), (2, 1, prefab(MARKER))]);
    let view = View {
        tiles: Some(Selection::rect(Coord3::new(1, 1, 1), Coord3::new(1, 1, 1))),
        ..View::default()
    };
    let outcome = pipes(&f, &map, &view);
    assert_eq!(outcome.replaced, 1);
    assert_eq!(applied(map.clone(), outcome, 2, 1), [prefab(MARKER)]);
    let outcome = pipes(&f, &map, &view);
    assert_eq!(applied(map, outcome, 1, 1), [with_dir(SIMPLE, 4)]);
}

#[test]
fn hidden_markers_are_left_alone_but_hidden_neighbours_count() {
    let f = fixture();
    let map = map(&[
        (2, 2, prefab(MARKER)),
        (3, 2, with_dir("/obj/atmos/vent", 8)),
    ]);
    let mut view = View::default();
    view.visibility.set_hidden("/obj/atmos/pipe", true);
    let outcome = pipes(&f, &map, &view);
    assert!(outcome.transaction.is_empty());
    assert_eq!(outcome.hidden, 1);

    let view = View {
        atom_filter: AtomFilter::Hide([(Coord3::new(2, 2, 1), 0)].into()),
        ..View::default()
    };
    assert_eq!(pipes(&f, &map, &view).hidden, 1);

    let mut view = View::default();
    view.visibility.set_hidden("/obj/atmos/vent", true);
    assert_eq!(pipes(&f, &map, &view).replaced, 1);
}

#[test]
fn marker_vars_are_kept() {
    let f = fixture();
    let named = with_var(MARKER, "name", Constant::string("main"));
    let map = map(&[(2, 2, named), (3, 2, prefab(MARKER))]);
    let outcome = pipes(&f, &map, &View::default());
    let new = applied(map, outcome, 2, 2).remove(0);
    assert_eq!(new.path, SIMPLE);
    assert_eq!(new.vars.get("name"), Some(&Constant::string("main")));
}

/// The user's flow: a marker dropped on a straight pipe to branch off to a vent. The straight
/// pipe under it goes.
#[test]
fn pipes_the_result_covers_are_removed() {
    let f = fixture();
    let red = "/obj/atmos/pipe/simple/hidden/red";
    let vent = with_dir("/obj/atmos/vent", 8);
    let mut atoms = markers("ns");
    atoms.extend([
        (3, 2, vent),
        (2, 2, prefab(SIMPLE)),
        (2, 2, prefab(MARKER)),
        (2, 2, prefab(MARKER)),
        (2, 2, prefab(red)),
        (2, 2, prefab("/obj/meter")),
    ]);
    let map = map(&atoms);
    let view = View {
        tiles: Some(Selection::rect(Coord3::new(2, 2, 1), Coord3::new(2, 2, 1))),
        ..View::default()
    };
    let outcome = pipes(&f, &map, &view);
    assert_eq!((outcome.replaced, outcome.removed), (1, 2));
    assert!(outcome.unresolved.is_empty());
    // Other families and other atoms stay.
    assert_eq!(
        applied(map, outcome, 2, 2),
        [with_dir(MANIFOLD, 8), prefab(red), prefab("/obj/meter")]
    );
}

#[test]
fn a_four_way_that_stays_covers_every_pipe_of_its_family() {
    let f = fixture();
    let mut atoms = markers("nsew");
    atoms.extend([(2, 2, with_dir(SIMPLE, 5)), (2, 2, prefab(MARKER))]);
    let map = map(&atoms);
    let view = View {
        tiles: Some(Selection::rect(Coord3::new(2, 2, 1), Coord3::new(2, 2, 1))),
        ..View::default()
    };
    let outcome = pipes(&f, &map, &view);
    assert_eq!((outcome.replaced, outcome.removed), (0, 1));
    assert_eq!(applied(map, outcome, 2, 2), [prefab(MARKER)]);
}

#[test]
fn a_pipe_the_result_covers_only_partly_is_reported() {
    let f = fixture();
    // The marker only connects north and south; the bend under it also goes east.
    let mut atoms = markers("ns");
    atoms.extend([(2, 2, with_dir(SIMPLE, 5)), (2, 2, prefab(MARKER))]);
    let map = map(&atoms);
    let view = View {
        tiles: Some(Selection::rect(Coord3::new(2, 2, 1), Coord3::new(2, 2, 1))),
        ..View::default()
    };
    let outcome = pipes(&f, &map, &view);
    assert_eq!((outcome.replaced, outcome.removed), (1, 0));
    assert_eq!(outcome.unresolved[0].problem, Problem::Overlap);
    assert_eq!(
        applied(map, outcome, 2, 2),
        [with_dir(SIMPLE, 5), prefab(SIMPLE)]
    );
}

#[test]
fn nothing_is_removed_without_a_marker_that_resolves() {
    let f = fixture();
    // Two identical pipes and no marker; then a marker with nothing around.
    for second in [SIMPLE, MARKER] {
        let map = map(&[(2, 2, prefab(SIMPLE)), (2, 2, prefab(second))]);
        assert!(pipes(&f, &map, &View::default()).transaction.is_empty());
    }
}

#[test]
fn skipped_kinds_of_marker_are_left_alone() {
    let f = fixture();
    let red = "/obj/atmos/pipe/manifold4w/hidden/red";
    let map = map(&[
        (1, 1, prefab(MARKER)),
        (2, 1, prefab(MARKER)),
        (1, 3, prefab(red)),
        (2, 3, prefab(red)),
    ]);
    let skip = |families: &[&str], variants: &[&str]| View {
        skip: PipeSkip {
            families: families.iter().map(|s| s.to_string()).collect(),
            variants: variants.iter().map(|s| s.to_string()).collect(),
        },
        ..View::default()
    };
    let outcome = pipes(&f, &map, &skip(&["red"], &[]));
    assert_eq!((outcome.replaced, outcome.hidden), (2, 0));
    assert_eq!(applied(map.clone(), outcome, 1, 3), [prefab(red)]);
    assert!(
        pipes(&f, &map, &skip(&[], &["hidden"]))
            .transaction
            .is_empty()
    );
}

#[test]
fn skipped_cable_markers_are_left_alone_but_joined() {
    let f = fixture();
    let green = "/obj/cable/green/autowire";
    let map = map(&[
        (1, 1, prefab(WIRE)),
        (2, 1, prefab(WIRE)),
        (3, 3, prefab(green)),
    ]);
    let view = View {
        skip_wires: [green.to_owned()].into(),
        ..View::default()
    };
    let outcome = wires(&f, &map, &view);
    assert_eq!(outcome.replaced, 2);
    assert!(outcome.unresolved.is_empty());
}

#[test]
fn choices_come_from_the_config_and_codebase() {
    let f = fixture();
    let families = pipe_families(&f.env, f.config.autopipe.as_ref().unwrap());
    let labels: Vec<&str> = families.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["generic", "supply", "red", "lonely"]);
    let markers = cable_markers(&f.env, f.config.autowire.as_ref().unwrap());
    let found: Vec<(&str, &str, Option<&str>)> = markers
        .iter()
        .map(|c| (c.label.as_str(), c.key.as_str(), c.color.as_deref()))
        .collect();
    assert_eq!(
        found,
        [
            ("green", "/obj/cable/green/autowire", Some("green")),
            ("red", WIRE, Some("red")),
        ]
    );
}

/// The cables a marker in the middle becomes, with markers on these sides.
fn wired(f: &Fixture, sides: &str) -> Vec<String> {
    let mut atoms = vec![(2, 2, prefab(WIRE))];
    atoms.extend(
        markers(sides)
            .into_iter()
            .map(|(x, y, _)| (x, y, prefab(WIRE))),
    );
    let map = map(&atoms);
    let outcome = wires(f, &map, &View::default());
    applied(map, outcome, 2, 2)
        .into_iter()
        .map(|p| p.path.trim_start_matches("/obj/cable/red/").to_owned())
        .collect()
}

#[test]
fn cables_follow_the_connected_sides() {
    let f = fixture();
    for (sides, cables) in [
        ("n", vec!["knot/north"]),
        ("w", vec!["knot/west"]),
        ("ns", vec!["straight/north_south"]),
        ("ew", vec!["straight/east_west"]),
        ("ne", vec!["corner/north_east"]),
        ("sw", vec!["corner/south_west"]),
        ("nse", vec!["straight/north_south", "corner/north_east"]),
        ("nsw", vec!["straight/north_south", "corner/north_west"]),
        ("new", vec!["straight/east_west", "corner/north_east"]),
        ("sew", vec!["straight/east_west", "corner/south_east"]),
        (
            "nsew",
            vec![
                "straight/north_south",
                "corner/north_east",
                "corner/south_west",
            ],
        ),
    ] {
        assert_eq!(wired(&f, sides), cables, "{sides}");
    }
}

#[test]
fn cables_join_their_own_color_where_it_points() {
    let f = fixture();
    let towards = with_var("/obj/cable", "icon_state", Constant::string("0-2"));
    let away = prefab("/obj/cable/red/straight/east_west");
    let green = prefab("/obj/cable/green/autowire");
    let map = map(&[
        (2, 2, with_var(WIRE, "name", Constant::string("w"))),
        (2, 3, towards),
        (2, 1, away),
        (3, 2, green),
    ]);
    let outcome = wires(&f, &map, &View::default());
    assert_eq!(outcome.replaced, 1);
    // The green marker has no green neighbour.
    assert_eq!(outcome.unresolved.len(), 1);
    let new = applied(map, outcome, 2, 2);
    assert_eq!(
        new,
        [with_var(
            "/obj/cable/red/knot/north",
            "name",
            Constant::string("w")
        )]
    );
}

#[test]
fn a_cable_already_there_is_not_laid_twice() {
    let f = fixture();
    let straight = "/obj/cable/red/straight/north_south";
    let map = map(&[
        (2, 2, prefab(straight)),
        (2, 2, prefab(WIRE)),
        (2, 3, prefab(WIRE)),
        (2, 1, prefab(WIRE)),
    ]);
    let view = View {
        tiles: Some(Selection::rect(Coord3::new(2, 2, 1), Coord3::new(2, 2, 1))),
        ..View::default()
    };
    let outcome = wires(&f, &map, &view);
    assert_eq!(applied(map, outcome, 2, 2), [prefab(straight)]);
}
