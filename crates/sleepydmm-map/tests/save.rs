//! Saving keeps diffs minimal: see DESIGN.md, "Saving and keys".

use std::path::PathBuf;

use sleepydmm_map::{
    Constant, Coord3, GridMap, LineEnding, MapError, Prefab, Tile, TileGrid, TileKey, Transaction,
    assign_keys, diff_tiles,
};

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn fixture_text() -> String {
    std::fs::read_to_string(fixture_path("small.dmm")).unwrap()
}

fn load_fixture() -> GridMap {
    GridMap::from_file(&fixture_path("small.dmm")).unwrap()
}

/// Loads TGM text through a temporary file (SpacemanDMM only reads from paths).
fn load_text(text: &str) -> GridMap {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("map.dmm");
    std::fs::write(&path, text).unwrap();
    GridMap::from_file(&path).unwrap()
}

fn prefabs(paths: &[&str]) -> Vec<Prefab> {
    paths.iter().map(|&p| Prefab::from_path(p)).collect()
}

fn set_prefabs(map: &mut GridMap, coord: Coord3, paths: &[&str]) {
    let mut tx = Transaction::new();
    tx.set_tile(coord, prefabs(paths));
    map.apply(tx).unwrap();
}

/// The key a tile was saved with.
fn saved_key(map: &GridMap, coord: Coord3) -> TileKey {
    let keys = assign_keys(map).unwrap();
    keys.tile_keys[map.grid().index_of(coord).unwrap()]
}

/// Lines of `after` that are not in `before` and vice versa, ignoring order.
fn changed_lines(before: &str, after: &str) -> (Vec<String>, Vec<String>) {
    let diff = similar::TextDiff::from_lines(before, after);
    let mut removed = Vec::new();
    let mut added = Vec::new();
    for change in diff.iter_all_changes() {
        let line = change.value().trim_end().to_owned();
        match change.tag() {
            similar::ChangeTag::Delete => removed.push(line),
            similar::ChangeTag::Insert => added.push(line),
            similar::ChangeTag::Equal => {}
        }
    }
    (removed, added)
}

#[test]
fn unchanged_map_saves_identically() {
    assert_eq!(load_fixture().to_tgm_string().unwrap(), fixture_text());
}

#[test]
fn key_length_is_kept_even_when_shorter_keys_would_do() {
    let map = load_fixture();
    assert_eq!(map.key_length, 3);
    assert_eq!(assign_keys(&map).unwrap().key_length, 3);
}

#[test]
fn duplicate_dictionary_entries_are_kept() {
    let saved = load_fixture().to_tgm_string().unwrap();
    assert!(saved.contains("\"aaa\" = ("));
    assert!(saved.contains("\"aad\" = ("));
}

#[test]
fn editing_one_tile_of_a_shared_key_changes_one_grid_line() {
    let mut map = load_fixture();
    // (1,2) uses "aae" like the rest of column 1; give it the contents of "aaa".
    set_prefabs(
        &mut map,
        Coord3::new(1, 2, 1),
        &["/turf/simulated/floor", "/area/hall"],
    );
    let saved = map.to_tgm_string().unwrap();
    let (removed, added) = changed_lines(&fixture_text(), &saved);
    assert_eq!(removed, vec!["aae"]);
    assert_eq!(added, vec!["aaa"]);
}

#[test]
fn new_contents_on_a_shared_key_get_a_new_key() {
    let mut map = load_fixture();
    let coord = Coord3::new(1, 2, 1);
    set_prefabs(
        &mut map,
        coord,
        &["/turf/simulated/floor/tiled", "/area/hall"],
    );
    let key = saved_key(&map, coord).display(3).to_string();
    assert!(!["aaa", "aab", "aac", "aad", "aae"].contains(&key.as_str()));
    let saved = map.to_tgm_string().unwrap();
    let (removed, added) = changed_lines(&fixture_text(), &saved);
    assert_eq!(removed, vec!["aae"]);
    assert_eq!(
        added,
        vec![
            format!("\"{key}\" = ("),
            "/turf/simulated/floor/tiled,".to_owned(),
            "/area/hall)".to_owned(),
            key.clone(),
        ]
    );
}

#[test]
fn new_keys_are_deterministic_and_follow_contents() {
    let edit = |coord: Coord3| {
        let mut map = load_fixture();
        set_prefabs(
            &mut map,
            coord,
            &["/turf/simulated/floor/tiled", "/area/hall"],
        );
        saved_key(&map, coord)
    };
    // The same contents get the same new key, wherever they are placed.
    assert_eq!(edit(Coord3::new(1, 2, 1)), edit(Coord3::new(1, 2, 1)));
    assert_eq!(edit(Coord3::new(1, 2, 1)), edit(Coord3::new(1, 3, 1)));
}

#[test]
fn edited_tile_reuses_an_unused_source_key_with_its_contents() {
    // Swap the only "aab" tile (2,2) and the only "aac" tile (3,2): StrongDMM keeps both
    // dictionary entries and only the two grid lines change.
    let mut map = load_fixture();
    let aab = map
        .grid()
        .get(Coord3::new(2, 2, 1))
        .unwrap()
        .prefabs
        .clone();
    let aac = map
        .grid()
        .get(Coord3::new(3, 2, 1))
        .unwrap()
        .prefabs
        .clone();
    let mut tx = Transaction::new();
    tx.set_tile(Coord3::new(2, 2, 1), aac);
    tx.set_tile(Coord3::new(3, 2, 1), aab);
    map.apply(tx).unwrap();
    let saved = map.to_tgm_string().unwrap();
    let (removed, added) = changed_lines(&fixture_text(), &saved);
    assert_eq!(removed, vec!["aab", "aac"]);
    assert_eq!(added, vec!["aac", "aab"]);
}

#[test]
fn reused_source_key_beats_claiming_a_key_for_new_contents() {
    // (2,2) is the only "aab" tile and gets new contents, so it could claim "aab" for them. (3,3)
    // gets the old "aab" contents and must keep "aab" for them, although (2,2) comes first in index
    // order: reusing a key by contents runs before claiming a key for new contents.
    let mut map = load_fixture();
    let aab = map
        .grid()
        .get(Coord3::new(2, 2, 1))
        .unwrap()
        .prefabs
        .clone();
    let mut tx = Transaction::new();
    tx.set_tile(
        Coord3::new(2, 2, 1),
        prefabs(&["/obj/new", "/turf/simulated/floor", "/area/hall"]),
    );
    tx.set_tile(Coord3::new(3, 3, 1), aab);
    map.apply(tx).unwrap();
    assert_eq!(saved_key(&map, Coord3::new(3, 3, 1)), TileKey(1));
    assert_ne!(saved_key(&map, Coord3::new(2, 2, 1)), TileKey(1));
}

#[test]
fn a_key_used_by_one_edited_tile_keeps_its_key_with_new_contents() {
    let mut map = load_fixture();
    // (2,2) is the only "aab" tile.
    set_prefabs(
        &mut map,
        Coord3::new(2, 2, 1),
        &[
            "/obj/machinery/light",
            "/turf/simulated/floor",
            "/area/hall",
        ],
    );
    let saved = map.to_tgm_string().unwrap();
    let (removed, added) = changed_lines(&fixture_text(), &saved);
    // Only the dictionary entry changes; the grid still says "aab".
    assert!(!removed.iter().any(|l| l == "aab"));
    assert!(added.contains(&"/obj/machinery/light,".to_owned()));
    assert!(saved.contains("\"aab\" = (\n/obj/machinery/light,"));
}

#[test]
fn unused_keys_are_dropped() {
    let mut map = load_fixture();
    // (3,2) is the only "aac" tile; give it the contents of "aaa".
    set_prefabs(
        &mut map,
        Coord3::new(3, 2, 1),
        &["/turf/simulated/floor", "/area/hall"],
    );
    let saved = map.to_tgm_string().unwrap();
    assert!(!saved.contains("aac"));
}

#[test]
fn saved_map_reloads_to_the_same_tiles() {
    let mut map = load_fixture();
    set_prefabs(
        &mut map,
        Coord3::new(3, 3, 1),
        &["/turf/space", "/area/space"],
    );
    let reloaded = load_text(&map.to_tgm_string().unwrap());
    assert!(diff_tiles(&map, &reloaded).is_empty());
}

#[test]
fn crlf_line_endings_are_kept() {
    let crlf = fixture_text().replace('\n', "\r\n");
    let map = load_text(&crlf);
    assert_eq!(map.line_ending, LineEnding::CrLf);
    assert_eq!(map.to_tgm_string().unwrap(), crlf);
}

#[test]
fn new_map_uses_one_character_keys() {
    let map = GridMap::new(
        Coord3::new(2, 2, 1),
        prefabs(&["/turf/space", "/area/space"]),
    );
    let keys = assign_keys(&map).unwrap();
    assert_eq!(keys.key_length, 1);
    assert_eq!(keys.dictionary.len(), 1);
    let saved = map.to_tgm_string().unwrap();
    assert!(diff_tiles(&map, &load_text(&saved)).is_empty());
}

#[test]
fn key_length_grows_when_keys_run_out() {
    let grid = TileGrid::from_fn(Coord3::new(60, 1, 1), |c| {
        let mut prefab = Prefab::from_path("/obj/thing");
        prefab
            .vars
            .insert("name".into(), Constant::string(format!("thing {}", c.x)));
        Tile::new(vec![prefab])
    });
    let map = GridMap::from_grid(grid);
    let keys = assign_keys(&map).unwrap();
    assert_eq!(keys.key_length, 2);
    assert_eq!(keys.dictionary.len(), 60);
    assert!(diff_tiles(&map, &load_text(&map.to_tgm_string().unwrap())).is_empty());
}

#[test]
fn too_many_distinct_tiles_is_an_error() {
    let grid = TileGrid::from_fn(Coord3::new(256, 256, 1), |c| {
        let mut prefab = Prefab::from_path("/obj/thing");
        prefab
            .vars
            .insert("id".into(), Constant::Float((c.x * 1000 + c.y) as f32));
        Tile::new(vec![prefab])
    });
    let map = GridMap::from_grid(grid);
    assert!(matches!(assign_keys(&map), Err(MapError::OutOfKeys)));
}
