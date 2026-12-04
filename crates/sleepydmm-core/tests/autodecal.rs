//! Autodecals against a tiny codebase.

use sleepydmm_core::Document;
use sleepydmm_core::autodecal::{Options, Outcome, Pattern, autodecal, colors};
use sleepydmm_core::env::{AutoDecals, CodebaseConfig, Environment};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::view::{AtomFilter, Visibility};

const CODE: &str = r#"
/obj/decal
	dir = 2
/obj/decal/corner
/obj/decal/corner/diagonal
/obj/decal/corner/full
/obj/decal/corner/beige
/obj/decal/corner/beige/diagonal
/obj/decal/corner/beige/full
/obj/decal/corner/blue
/obj/decal/corner/blue/diagonal
/obj/decal/corner/blue/full
/obj/decal/corner/half
/obj/decal/corner/half/full
/obj/decal/stripe
/obj/table
/turf/floor
/area/a
"#;

const BEIGE: &str = "/obj/decal/corner/beige";
const BLUE: &str = "/obj/decal/corner/blue";

fn environment() -> Environment {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("test.dme"),
        "#include \"code.dm\"
",
    )
    .unwrap();
    std::fs::write(dir.path().join("code.dm"), CODE).unwrap();
    Environment::load(&dir.path().join("test.dme")).unwrap()
}

fn rules() -> AutoDecals {
    AutoDecals {
        base: "/obj/decal/corner".to_owned(),
        diagonal: "diagonal".to_owned(),
        full: "full".to_owned(),
    }
}

fn plain() -> Vec<Prefab> {
    vec![
        Prefab::from_path("/turf/floor"),
        Prefab::from_path("/area/a"),
    ]
}

fn decal(path: &str, dir: Option<u8>) -> Prefab {
    let mut prefab = Prefab::from_path(path);
    if let Some(dir) = dir {
        prefab
            .vars
            .insert("dir".to_owned(), Constant::Float(f32::from(dir)));
    }
    prefab
}

fn options(pattern: Pattern) -> Options {
    Options {
        pattern,
        colors: [BEIGE.to_owned(), BLUE.to_owned()],
        replace: true,
    }
}

fn run(env: &Environment, map: &GridMap, selection: &Selection, options: &Options) -> Outcome {
    autodecal(
        map,
        env,
        &rules(),
        selection,
        &Visibility::default(),
        &AtomFilter::Off,
        options,
    )
    .unwrap()
}

fn square(x0: i32, y0: i32, size: i32) -> Selection {
    Selection::rect(
        Coord3::new(x0, y0, 1),
        Coord3::new(x0 + size - 1, y0 + size - 1, 1),
    )
}

/// The quarters each colour paints on a tile.
fn painted(map: &GridMap, x: i32, y: i32) -> [u8; 2] {
    let mut painted = [0, 0];
    for prefab in &map.grid().get(Coord3::new(x, y, 1)).unwrap().prefabs {
        let Some(rest) = prefab.path.strip_prefix("/obj/decal/corner/") else {
            continue;
        };
        let (color, shape) = rest.split_once('/').unwrap_or((rest, ""));
        let dir = prefab
            .vars
            .get("dir")
            .and_then(Constant::to_int)
            .unwrap_or(2) as u8;
        let quarters = match (shape, dir) {
            ("", dir) => dir,
            ("diagonal", 2 | 1) => 3,
            ("diagonal", _) => 12,
            // All but the quarter anticlockwise from `dir`.
            ("full", 1) => 15 - 8,
            ("full", 4) => 15 - 1,
            ("full", 2) => 15 - 4,
            ("full", _) => 15 - 2,
            _ => panic!("unexpected decal {rest}"),
        };
        let index = usize::from(color == "blue");
        assert_eq!(painted[index] & quarters, 0, "painted twice at {x},{y}");
        painted[index] |= quarters;
    }
    painted
}

fn decals(map: &GridMap, x: i32, y: i32) -> Vec<Prefab> {
    let tile = &map.grid().get(Coord3::new(x, y, 1)).unwrap().prefabs;
    tile[..tile.len() - 2].to_vec()
}

/// Applies a run and checks that undoing it restores the map.
fn apply(env: &Environment, map: GridMap, selection: &Selection, options: &Options) -> GridMap {
    let before = map.grid().clone();
    let mut doc = Document::new(map);
    let outcome = run(env, doc.map(), selection, options);
    doc.apply("Autodecals", outcome.transaction).unwrap();
    let after = doc.map().clone();
    doc.undo().unwrap();
    assert_eq!(doc.map().grid(), &before);
    after
}

#[test]
fn colors_have_both_subtypes() {
    let env = environment();
    assert_eq!(colors(&env, &rules()), [BEIGE, BLUE]);
    let map = GridMap::new(Coord3::new(1, 1, 1), plain());
    let mut half = options(Pattern::TwoColorBorders);
    half.colors[1] = "/obj/decal/corner/half".to_owned();
    let run = |options: &Options| {
        autodecal(
            &map,
            &env,
            &rules(),
            &square(1, 1, 1),
            &Visibility::default(),
            &AtomFilter::Off,
            options,
        )
    };
    let error = run(&half).unwrap_err();
    assert_eq!(error.0, "/obj/decal/corner/half/diagonal");
    // The second colour doesn't matter to a pattern of one.
    half.pattern = Pattern::Borders;
    assert!(run(&half).is_ok());
}

/// As the author's test map has them: squares of 5 by 5.
#[test]
fn borders() {
    let env = environment();
    let map = GridMap::new(Coord3::new(7, 7, 1), plain());
    let map = apply(&env, map, &square(2, 2, 5), &options(Pattern::Borders));
    let full = format!("{BEIGE}/full");
    assert_eq!(decals(&map, 2, 6), [decal(&full, Some(8))]);
    assert_eq!(decals(&map, 6, 6), [decal(&full, Some(1))]);
    assert_eq!(decals(&map, 6, 2), [decal(&full, Some(4))]);
    assert_eq!(decals(&map, 2, 2), [decal(&full, None)]);
    assert_eq!(decals(&map, 2, 4), [decal(BEIGE, Some(9))]);
    assert_eq!(decals(&map, 4, 6), [decal(BEIGE, Some(5))]);
    assert_eq!(decals(&map, 6, 4), [decal(BEIGE, Some(6))]);
    assert_eq!(decals(&map, 4, 2), [decal(BEIGE, Some(10))]);
    assert_eq!(decals(&map, 4, 4), []);
    assert_eq!(decals(&map, 1, 4), []);
}

#[test]
fn checkerboards() {
    let env = environment();
    let new = || GridMap::new(Coord3::new(1, 1, 1), plain());
    let one = square(1, 1, 1);
    let tile = |pattern| decals(&apply(&env, new(), &one, &options(pattern)), 1, 1);
    let diagonal = format!("{BEIGE}/diagonal");
    assert_eq!(tile(Pattern::Checkerboard), [decal(&diagonal, None)]);
    assert_eq!(
        tile(Pattern::InverseCheckerboard),
        [decal(&diagonal, Some(4))]
    );
    assert_eq!(
        tile(Pattern::TwoColorCheckerboard),
        [decal(BEIGE, Some(1)), decal(BLUE, None)]
    );
    assert_eq!(
        tile(Pattern::TwoColorInverseCheckerboard),
        [decal(BEIGE, Some(4)), decal(BLUE, Some(8))]
    );
    // All four quarters are on the edge of a lone tile.
    assert_eq!(
        tile(Pattern::Borders),
        [decal(BEIGE, Some(5)), decal(BEIGE, Some(10))]
    );
}

#[test]
fn two_colour_borders() {
    let env = environment();
    let map = GridMap::new(Coord3::new(5, 5, 1), plain());
    let map = apply(
        &env,
        map,
        &square(1, 1, 5),
        &options(Pattern::TwoColorBorders),
    );
    // Beige north west (1) and south east (2), blue north east (4) and south west (8).
    assert_eq!(painted(&map, 1, 5), [1, 4 | 8]);
    assert_eq!(painted(&map, 5, 5), [1 | 2, 4]);
    assert_eq!(painted(&map, 5, 1), [2, 4 | 8]);
    assert_eq!(painted(&map, 1, 1), [1 | 2, 8]);
    assert_eq!(painted(&map, 3, 5), [1, 4]);
    assert_eq!(painted(&map, 1, 3), [1, 8]);
    assert_eq!(painted(&map, 5, 3), [2, 4]);
    assert_eq!(painted(&map, 3, 1), [2, 8]);
    assert_eq!(painted(&map, 3, 3), [0, 0]);
}

#[test]
fn the_bend_of_an_l_gets_its_corner() {
    let env = environment();
    let map = GridMap::new(Coord3::new(4, 4, 1), plain());
    let mut shape = square(1, 1, 4);
    shape.remove(&square(3, 3, 2));
    let map = apply(&env, map, &shape, &options(Pattern::Borders));
    // The tile at the bend touches the outside only by its north east corner.
    assert_eq!(decals(&map, 2, 2), [decal(BEIGE, Some(4))]);
    // Beside it, whole sides are outside.
    assert_eq!(decals(&map, 2, 3), [decal(BEIGE, Some(6))]);
    assert_eq!(decals(&map, 3, 2), [decal(BEIGE, Some(5))]);
    assert_eq!(decals(&map, 3, 3), []);
}

#[test]
fn existing_decals_are_replaced_or_kept() {
    let env = environment();
    let mut tile = vec![
        Prefab::from_path("/obj/decal/stripe"),
        decal(BLUE, Some(1)),
        Prefab::from_path("/obj/table"),
    ];
    tile.extend(plain());
    let mut map = GridMap::new(Coord3::new(3, 3, 1), plain());
    let mut tx = Transaction::new();
    tx.set_tile(Coord3::new(2, 2, 1), tile);
    map.apply(tx).unwrap();
    let all = square(1, 1, 3);
    let paths =
        |map: &GridMap| -> Vec<String> { decals(map, 2, 2).into_iter().map(|p| p.path).collect() };

    // The middle of a border keeps no decal; the new ones take the old one's place elsewhere.
    let borders = options(Pattern::Borders);
    let outcome = run(&env, &map, &all, &borders);
    assert_eq!((outcome.added, outcome.removed), (8, 1));
    let replaced = apply(&env, map.clone(), &all, &borders);
    assert_eq!(paths(&replaced), ["/obj/decal/stripe", "/obj/table"]);
    let checker = options(Pattern::Checkerboard);
    let replaced = apply(&env, map.clone(), &all, &checker);
    let diagonal = format!("{BEIGE}/diagonal");
    assert_eq!(
        paths(&replaced),
        ["/obj/decal/stripe", &diagonal, "/obj/table"]
    );
    // Running it again changes nothing.
    assert!(run(&env, &replaced, &all, &checker).transaction.is_empty());

    let kept = Options {
        replace: false,
        ..checker.clone()
    };
    let added = apply(&env, map.clone(), &all, &kept);
    assert_eq!(
        paths(&added),
        ["/obj/decal/stripe", BLUE, &diagonal, "/obj/table"]
    );

    // Decals the view hides stay.
    let mut visibility = Visibility::default();
    visibility.set_hidden(BLUE, true);
    let outcome = autodecal(
        &map,
        &env,
        &rules(),
        &all,
        &visibility,
        &AtomFilter::Off,
        &checker,
    )
    .unwrap();
    assert_eq!((outcome.removed, outcome.hidden), (0, 1));
}

#[test]
fn aurora_has_a_config() {
    let config = CodebaseConfig::for_dme(std::path::Path::new("aurorastation.dme")).unwrap();
    assert_eq!(
        config.autodecals.unwrap().base,
        "/obj/effect/floor_decal/corner"
    );
}
