use std::collections::BTreeSet;

use super::*;

const INSERT: &str = "/obj/effect/marker/insert/room";
const EXTRACT: &str = "/obj/effect/marker/extract/room";
const NOOP_TURF: &str = "/turf/template_noop";
const NOOP_AREA: &str = "/area/template_noop";

fn prefab(path: &str) -> Prefab {
    Prefab::from_path(path)
}

fn with_var(path: &str, name: &str, value: Constant) -> Prefab {
    let mut prefab = prefab(path);
    prefab.vars.insert(name.to_owned(), value);
    prefab
}

fn dir_folder() -> PathBuf {
    PathBuf::from("no-such-folder-mapmanip-test")
}

fn submaps_path() -> PathBuf {
    dir_folder().join("subs.dmm")
}

/// A 10x10 map of `/turf/floor` in `/area/main`, with the given extra atoms on some tiles.
fn parent(extra: &[(Coord3, Prefab)]) -> GridMap {
    let grid = TileGrid::from_fn(Coord3::new(10, 10, 1), |coord| {
        let mut prefabs: Vec<Prefab> = extra
            .iter()
            .filter(|(at, _)| *at == coord)
            .map(|(_, p)| p.clone())
            .collect();
        prefabs.push(prefab("/turf/floor"));
        prefabs.push(prefab("/area/main"));
        Tile::new(prefabs)
    });
    GridMap::from_grid(grid)
}

/// A 15x3 submaps file of three 3x3 submaps (corners at x 1, 6, 11), each with its own turf
/// (`/turf/v0`, `/turf/v1`, `/turf/v2`) in `/area/sub`; `markers` are put on their corners.
fn submaps(markers: [Prefab; 3]) -> GridMap {
    let grid = TileGrid::from_fn(Coord3::new(15, 3, 1), |coord| {
        let n = (coord.x - 1) / 5;
        let mut prefabs = Vec::new();
        if (coord.x - 1) % 5 == 0 && coord.y == 1 {
            prefabs.push(markers[n as usize].clone());
        }
        prefabs.push(prefab(&format!("/turf/v{n}")));
        prefabs.push(prefab("/area/sub"));
        Tile::new(prefabs)
    });
    GridMap::from_grid(grid)
}

fn plain_submaps() -> GridMap {
    submaps([prefab(EXTRACT), prefab(EXTRACT), prefab(EXTRACT)])
}

fn config(can_repeat: bool) -> Vec<Manipulation> {
    vec![Manipulation::SubmapExtractInsert {
        submap_size_x: 3,
        submap_size_y: 3,
        submap_size_z: 1,
        submaps_dmm: "subs.dmm".to_owned(),
        marker_extract: EXTRACT.to_owned(),
        marker_insert: INSERT.to_owned(),
        submaps_can_repeat: can_repeat,
    }]
}

fn run_with(
    map: &GridMap,
    subs: &GridMap,
    config: &[Manipulation],
    seed: u64,
    picks: Picks,
) -> Result<Outcome, MapmanipError> {
    let path = submaps_path();
    let options = Options {
        seed,
        picks,
        open: vec![(path.as_path(), subs)],
        skip_orientation: false,
    };
    run(map, &dir_folder(), config, &options)
}

fn turf_at(map: &GridMap, x: i32, y: i32) -> String {
    let tile = map.grid().get(Coord3::new(x, y, 1)).unwrap();
    tile.prefabs
        .iter()
        .find(|p| atom_kind(&p.path) == AtomKind::Turf)
        .unwrap()
        .path
        .clone()
}

fn paths_at(map: &GridMap, x: i32, y: i32) -> Vec<String> {
    let tile = map.grid().get(Coord3::new(x, y, 1)).unwrap();
    tile.prefabs.iter().map(|p| p.path.clone()).collect()
}

#[test]
fn a_submap_fills_the_region_north_east_of_its_marker() {
    let map = parent(&[(Coord3::new(4, 5, 1), prefab(INSERT))]);
    let outcome = run_with(&map, &plain_submaps(), &config(false), 1, Picks::new()).unwrap();
    assert_eq!(outcome.inserted.len(), 1);
    let insertion = &outcome.inserted[0];
    assert_eq!(
        insertion.region(),
        (Coord3::new(4, 5, 1), Coord3::new(6, 7, 1))
    );
    assert_eq!(insertion.choices.len(), 3);
    assert_eq!(
        insertion.variant_label(),
        format!("{}/3", insertion.variant + 1)
    );
    assert_eq!(insertion.short_name(), "room");
    let turf = format!("/turf/v{}", insertion.variant);
    assert_eq!(insertion.inserted.from.x, 1 + 5 * insertion.variant as i32);
    for x in 4..=6 {
        for y in 5..=7 {
            assert_eq!(turf_at(&outcome.map, x, y), turf);
            assert!(paths_at(&outcome.map, x, y).contains(&"/area/sub".to_owned()));
        }
    }
    // Around it, nothing changed.
    assert_eq!(turf_at(&outcome.map, 3, 5), "/turf/floor");
    assert_eq!(turf_at(&outcome.map, 7, 7), "/turf/floor");
    assert_eq!(turf_at(&outcome.map, 4, 8), "/turf/floor");
}

#[test]
fn noop_turf_and_area_keep_the_map_s_and_add_atoms() {
    let map = parent(&[
        (Coord3::new(1, 1, 1), prefab(INSERT)),
        (Coord3::new(2, 1, 1), prefab("/obj/table")),
    ]);
    // One submap: noop turf and area everywhere, a lamp on its second tile.
    let subs = GridMap::from_grid(TileGrid::from_fn(Coord3::new(3, 3, 1), |c| {
        let mut prefabs = Vec::new();
        if c == Coord3::new(1, 1, 1) {
            prefabs.push(prefab(EXTRACT));
        }
        if c == Coord3::new(2, 1, 1) {
            prefabs.push(prefab("/obj/lamp"));
        }
        prefabs.push(prefab(NOOP_TURF));
        prefabs.push(prefab(NOOP_AREA));
        Tile::new(prefabs)
    }));
    let outcome = run_with(&map, &subs, &config(false), 0, Picks::new()).unwrap();
    assert_eq!(
        paths_at(&outcome.map, 2, 1),
        ["/obj/table", "/obj/lamp", "/turf/floor", "/area/main"]
    );
    assert_eq!(paths_at(&outcome.map, 3, 3), ["/turf/floor", "/area/main"]);
}

#[test]
fn the_marker_dir_says_which_corner_or_edge_it_is_on() {
    let size = Coord3::new(3, 3, 1);
    let marker = Coord3::new(5, 5, 1);
    let cases = [
        (1, (4, 5)),  // NORTH: bottom centre
        (2, (4, 3)),  // SOUTH: top centre
        (4, (5, 4)),  // EAST: left middle
        (8, (3, 4)),  // WEST: right middle
        (5, (5, 5)),  // NORTHEAST: bottom left
        (9, (3, 5)),  // NORTHWEST: bottom right
        (6, (5, 3)),  // SOUTHEAST: top left
        (10, (3, 3)), // SOUTHWEST: top right
    ];
    for (dir, (x, y)) in cases {
        assert_eq!(
            insert_corner(marker, dir, size),
            Coord3::new(x, y, 1),
            "dir {dir}"
        );
        let map = parent(&[(marker, with_var(INSERT, "dir", Constant::Float(dir as f32)))]);
        let outcome = run_with(&map, &plain_submaps(), &config(false), 0, Picks::new()).unwrap();
        assert_eq!(
            outcome.inserted[0].inserted.at,
            Coord3::new(x, y, 1),
            "dir {dir}"
        );
    }
}

#[test]
fn a_seed_always_gives_the_same_result_and_seeds_differ() {
    let map = parent(&[
        (Coord3::new(1, 1, 1), prefab(INSERT)),
        (Coord3::new(5, 5, 1), prefab(INSERT)),
    ]);
    let subs = plain_submaps();
    let picked = |seed| {
        let outcome = run_with(&map, &subs, &config(false), seed, Picks::new()).unwrap();
        let mut variants: Vec<(Coord3, usize)> = outcome
            .inserted
            .iter()
            .map(|i| (i.inserted.at, i.variant))
            .collect();
        variants.sort_by_key(|(at, _)| (at.x, at.y));
        (variants, outcome.map.grid().clone())
    };
    for seed in 0..5 {
        assert_eq!(picked(seed), picked(seed));
    }
    let distinct: BTreeSet<Vec<usize>> = (0..30)
        .map(|seed| picked(seed).0.into_iter().map(|(_, v)| v).collect())
        .collect();
    assert!(distinct.len() > 1, "every seed picked {distinct:?}");
}

#[test]
fn submaps_that_cant_repeat_are_each_used_once() {
    let markers: Vec<(Coord3, Prefab)> = [1, 4, 7]
        .iter()
        .map(|&x| (Coord3::new(x, 1, 1), prefab(INSERT)))
        .collect();
    let map = parent(&markers);
    for seed in 0..10 {
        let outcome = run_with(&map, &plain_submaps(), &config(false), seed, Picks::new()).unwrap();
        let used: BTreeSet<usize> = outcome.inserted.iter().map(|i| i.variant).collect();
        assert_eq!(used.len(), 3, "seed {seed}");
    }
    // A fourth insert point has nothing left.
    let mut more = markers.clone();
    more.push((Coord3::new(1, 5, 1), prefab(INSERT)));
    let error = run_with(
        &parent(&more),
        &plain_submaps(),
        &config(false),
        0,
        Picks::new(),
    )
    .unwrap_err();
    assert!(error.0.contains("no extractions found"), "{error}");
}

#[test]
fn weight_0_is_picked_only_when_nothing_else_is_left() {
    let zero = with_var(EXTRACT, "weight", Constant::Float(0.0));
    let subs = submaps([zero.clone(), zero, prefab(EXTRACT)]);
    let map = parent(&[(Coord3::new(1, 1, 1), prefab(INSERT))]);
    for seed in 0..20 {
        let outcome = run_with(&map, &subs, &config(true), seed, Picks::new()).unwrap();
        assert_eq!(outcome.inserted[0].variant, 2, "seed {seed}");
    }
}

#[test]
fn a_singleton_is_used_once_across_variants() {
    let single = with_var(EXTRACT, "singleton_id", Constant::String("one".into()));
    let subs = submaps([single.clone(), single, prefab(EXTRACT)]);
    let map = parent(&[
        (Coord3::new(1, 1, 1), prefab(INSERT)),
        (Coord3::new(5, 5, 1), prefab(INSERT)),
    ]);
    for seed in 0..20 {
        let outcome = run_with(&map, &subs, &config(true), seed, Picks::new()).unwrap();
        let singles = outcome.inserted.iter().filter(|i| i.variant < 2).count();
        assert!(singles <= 1, "seed {seed}");
    }
    assert_eq!(
        variants(&subs, EXTRACT)[0].singleton_id.as_deref(),
        Some("one")
    );
}

#[test]
fn a_pinned_variant_is_always_used() {
    let map = parent(&[
        (Coord3::new(1, 1, 1), prefab(INSERT)),
        (Coord3::new(5, 5, 1), prefab(INSERT)),
    ]);
    let mut picks = Picks::new();
    picks.insert(
        (INSERT.to_owned(), Coord3::new(5, 5, 1)),
        Coord3::new(6, 1, 1),
    );
    for seed in 0..20 {
        let outcome =
            run_with(&map, &plain_submaps(), &config(false), seed, picks.clone()).unwrap();
        for insertion in &outcome.inserted {
            if insertion.inserted.at == Coord3::new(5, 5, 1) {
                assert_eq!(insertion.variant, 1, "seed {seed}");
            } else {
                // Kept for the pinned point, though the other point was filled first or not.
                assert_ne!(insertion.variant, 1, "seed {seed}");
            }
        }
    }
}

#[test]
fn inserted_submaps_bring_insert_markers_for_later_manipulations() {
    const INNER_INSERT: &str = "/obj/effect/marker/insert/closet";
    const INNER_EXTRACT: &str = "/obj/effect/marker/extract/closet";
    // The room submaps carry a closet insert marker; the closet submap is 1x1.
    let subs = GridMap::from_grid(TileGrid::from_fn(Coord3::new(5, 3, 1), |c| {
        let mut prefabs = Vec::new();
        match (c.x, c.y) {
            (1, 1) => prefabs.push(prefab(EXTRACT)),
            (2, 2) => prefabs.push(prefab(INNER_INSERT)),
            (5, 1) => prefabs.push(prefab(INNER_EXTRACT)),
            _ => {}
        }
        let turf = if c.x == 5 {
            "/turf/closet"
        } else {
            "/turf/room"
        };
        prefabs.push(prefab(turf));
        prefabs.push(prefab("/area/sub"));
        Tile::new(prefabs)
    }));
    let mut manipulations = config(false);
    manipulations.push(Manipulation::SubmapExtractInsert {
        submap_size_x: 1,
        submap_size_y: 1,
        submap_size_z: 1,
        submaps_dmm: "subs.dmm".to_owned(),
        marker_extract: INNER_EXTRACT.to_owned(),
        marker_insert: INNER_INSERT.to_owned(),
        submaps_can_repeat: false,
    });
    let map = parent(&[(Coord3::new(3, 3, 1), prefab(INSERT))]);
    let outcome = run_with(&map, &subs, &manipulations, 0, Picks::new()).unwrap();
    assert_eq!(outcome.inserted.len(), 2);
    assert_eq!(outcome.inserted[1].inserted.at, Coord3::new(4, 4, 1));
    assert_eq!(turf_at(&outcome.map, 4, 4), "/turf/closet");
    assert_eq!(turf_at(&outcome.map, 3, 3), "/turf/room");
}

#[test]
fn repeat_runs_its_manipulations_again() {
    let map = parent(&[
        (Coord3::new(1, 1, 1), prefab(INSERT)),
        (Coord3::new(5, 5, 1), prefab(INSERT)),
    ]);
    let repeat = vec![Manipulation::RepeatManipulations {
        times: 2,
        what: config(true),
    }];
    let outcome = run_with(&map, &plain_submaps(), &repeat, 0, Picks::new()).unwrap();
    // The markers are covered by the first round, so the second inserts nothing.
    assert_eq!(outcome.inserted.len(), 2);
    assert_eq!(submap_inserts(&repeat).len(), 1);
}

#[test]
fn unchanged_tiles_keep_their_keys() {
    let path = dir_folder().join("parent.dmm");
    let text = parent(&[(Coord3::new(4, 5, 1), prefab(INSERT))])
        .to_tgm_string()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(path.file_name().unwrap());
    std::fs::write(&file, text).unwrap();
    let map = GridMap::from_file(&file).unwrap();
    let outcome = run_with(&map, &plain_submaps(), &config(false), 0, Picks::new()).unwrap();
    let key = |m: &GridMap, x, y| m.grid().get(Coord3::new(x, y, 1)).unwrap().key_suggestion;
    assert!(key(&map, 1, 1).is_some());
    assert_eq!(key(&outcome.map, 1, 1), key(&map, 1, 1));
    // And saving it works.
    outcome.map.save(&dir.path().join("out.dmm")).unwrap();
}

#[test]
fn random_orientation_can_be_left_out() {
    let map = parent(&[]);
    let config = vec![Manipulation::RepeatManipulations {
        times: 1,
        what: vec![Manipulation::RandomOrientation],
    }];
    let path = submaps_path();
    let subs = plain_submaps();
    let options = Options {
        open: vec![(path.as_path(), &subs)],
        skip_orientation: true,
        ..Options::default()
    };
    let outcome = run(&map, &dir_folder(), &config, &options).unwrap();
    assert_eq!(outcome.skipped, ["Random orientation"]);
    assert_eq!(outcome.map.grid(), map.grid());
}

#[test]
fn a_config_is_read_with_its_comments() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("x.jsonc");
    std::fs::write(
        &file,
        r#"[
    // the rooms
    {
        "type": "SubmapExtractInsert",
        "submap_size_x": 3, "submap_size_y": 3, "submap_size_z": 1,
        "submaps_dmm": "subs.dmm",
        "marker_extract": "/obj/effect/marker/extract/room",
        "marker_insert": "/obj/effect/marker/insert/room",
        "submaps_can_repeat": false
    }
]"#,
    )
    .unwrap();
    let config = read_config(&file).unwrap();
    assert_eq!(describe(&config[0]), "Submaps: room (3×3)");
    assert_eq!(config_path(Path::new("a/b.dmm")), Path::new("a/b.jsonc"));
    std::fs::write(&file, "[ { \"type\": \"Nope\" } ]").unwrap();
    assert!(read_config(&file).is_err());
}

#[test]
fn checks_find_what_would_go_wrong() {
    let path = submaps_path();
    let check_with = |map: &GridMap, subs: &GridMap, config: &[Manipulation]| {
        let known = |p: &str| p != "/obj/effect/marker/insert/typo";
        check(
            map,
            &dir_folder(),
            config,
            &[(path.as_path(), subs)],
            Some(&known),
        )
        .into_iter()
        .map(|p| p.message)
        .collect::<Vec<_>>()
    };
    let good = parent(&[(Coord3::new(1, 1, 1), prefab(INSERT))]);
    assert_eq!(
        check_with(&good, &plain_submaps(), &config(false)),
        Vec::<String>::new()
    );

    // An insert region off the map.
    let off = parent(&[(Coord3::new(9, 9, 1), prefab(INSERT))]);
    assert_eq!(
        check_with(&off, &plain_submaps(), &config(false)),
        ["room: the insert marker at (9, 9, 1) fills tiles off the map"]
    );

    // A submap off the edge of its file, and one with a tile lacking a turf.
    let mut subs = plain_submaps();
    let mut tx = Transaction::new();
    tx.set_tile(Coord3::new(7, 2, 1), vec![prefab("/area/sub")]);
    tx.set_tile(
        Coord3::new(14, 1, 1),
        vec![prefab(EXTRACT), prefab("/turf/v2"), prefab("/area/sub")],
    );
    subs.apply(tx).unwrap();
    assert_eq!(
        check_with(&good, &subs, &config(false)),
        [
            "room: the submap at (6, 1, 1) has a tile without a turf or area, at (7, 2, 1)",
            "room: the submap at (14, 1, 1) goes off the edge of subs.dmm",
        ]
    );

    // No submaps, and a marker type misspelt (so not in the code, and on no map).
    let mut typo = config(false);
    if let Manipulation::SubmapExtractInsert {
        marker_insert,
        marker_extract,
        ..
    } = &mut typo[0]
    {
        *marker_insert = "/obj/effect/marker/insert/typo".to_owned();
        *marker_extract = "/obj/effect/marker/extract/none".to_owned();
    }
    assert_eq!(
        check_with(&good, &plain_submaps(), &typo),
        [
            "/obj/effect/marker/insert/typo is not a type in the code",
            "typo: no none markers in subs.dmm",
            "typo: no typo insert markers on the map or in its submaps, so it does nothing",
        ]
    );

    // A submaps file that isn't there.
    let problems = check(&good, &dir_folder(), &config(false), &[], None);
    assert_eq!(problems.len(), 1);
    assert!(
        problems[0]
            .message
            .starts_with("Can't read the submaps file")
    );
}
