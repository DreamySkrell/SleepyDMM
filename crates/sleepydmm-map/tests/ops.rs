//! Property tests: random transactions on the fixture map undo exactly, and edited maps save and
//! load back to the same tiles.

use std::path::PathBuf;

use proptest::prelude::*;
use sleepydmm_map::{Constant, Coord3, GridMap, Op, Prefab, Transaction, diff_tiles};

fn fixture() -> GridMap {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/small.dmm");
    GridMap::from_file(&path).unwrap()
}

/// A prefab from a small pool, so edits often hit contents that already exist in the map.
fn prefab() -> impl Strategy<Value = Prefab> {
    prop_oneof![
        Just(Prefab::from_path("/turf/simulated/floor")),
        Just(Prefab::from_path("/turf/simulated/wall")),
        Just(Prefab::from_path("/area/hall")),
        Just(Prefab::from_path("/obj/machinery/light")),
        (0..3i32).prop_map(|n| {
            let mut p = Prefab::from_path("/obj/item/thing");
            p.vars.insert("pixel_x".into(), Constant::Float(n as f32));
            p
        }),
        Just({
            let mut p = Prefab::from_path("/obj/structure/cable");
            p.vars.insert("icon_state".into(), Constant::string("0-4"));
            p
        }),
    ]
}

/// Ops on a map that starts 3x3x1. Coordinates may fall outside after a shrink, so some
/// transactions are rejected, which is tested too.
fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        8 => (1..=4i32, 1..=4i32, prop::collection::vec(prefab(), 1..4)).prop_map(|(x, y, prefabs)| {
            Op::SetTile {
                coord: Coord3::new(x, y, 1),
                prefabs,
            }
        }),
        1 => (1..=4i32, 1..=4i32, 1..=2i32, prop::collection::vec(prefab(), 1..3)).prop_map(
            |(x, y, z, fill)| Op::Resize {
                size: Coord3::new(x, y, z),
                fill,
            }
        ),
    ]
}

fn load_text(text: &str) -> GridMap {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("map.dmm");
    std::fs::write(&path, text).unwrap();
    GridMap::from_file(&path).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(200))]

    #[test]
    fn undo_restores_and_redo_reapplies(ops in prop::collection::vec(op(), 1..12)) {
        let mut map = fixture();
        let original = map.grid().clone();
        let Ok(applied) = map.apply(Transaction { ops }) else {
            // Rejected transactions leave the map alone.
            prop_assert_eq!(map.grid(), &original);
            return Ok(());
        };
        let edited = map.grid().clone();
        let undone = map.apply(applied.inverse).unwrap();
        prop_assert_eq!(map.grid(), &original);
        map.apply(undone.inverse).unwrap();
        prop_assert_eq!(map.grid(), &edited);
    }

    #[test]
    fn edited_maps_save_and_load_the_same(ops in prop::collection::vec(op(), 1..12)) {
        let mut map = fixture();
        if map.apply(Transaction { ops }).is_err() {
            return Ok(());
        }
        let reloaded = load_text(&map.to_tgm_string().unwrap());
        prop_assert!(diff_tiles(&map, &reloaded).is_empty());
    }
}
