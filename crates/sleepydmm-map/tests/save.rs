//! Saving keeps diffs minimal: see DESIGN.md, "Saving and keys".

use std::path::PathBuf;

use sleepydmm_map::{
    Constant, Coord3, GridMap, LineEnding, MapError, Prefab, TileKey, assign_keys, diff_tiles,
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
    map.grid.get_mut(coord).unwrap().prefabs = prefabs(paths);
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
    set_prefabs(
        &mut map,
        Coord3::new(1, 2, 1),
        &["/turf/simulated/floor/tiled", "/area/hall"],
    );
    let saved = map.to_tgm_string().unwrap();
    let (removed, added) = changed_lines(&fixture_text(), &saved);
    assert_eq!(removed, vec!["aae"]);
    assert_eq!(
        added,
        vec![
            "\"aaf\" = (",
            "/turf/simulated/floor/tiled,",
            "/area/hall)",
            "aaf"
        ]
    );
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
    let saved = map.to_tgm_string().unwrap();
    assert!(saved.contains("\"a\" = ("));
    assert!(diff_tiles(&map, &load_text(&saved)).is_empty());
}

#[test]
fn key_length_grows_when_keys_run_out() {
    let mut map = GridMap::new(Coord3::new(60, 1, 1), vec![]);
    for x in 1..=60 {
        let mut prefab = Prefab::from_path("/obj/thing");
        prefab
            .vars
            .insert("name".into(), Constant::string(format!("thing {x}")));
        map.grid.get_mut(Coord3::new(x, 1, 1)).unwrap().prefabs = vec![prefab];
    }
    let keys = assign_keys(&map).unwrap();
    assert_eq!(keys.key_length, 2);
    assert_eq!(keys.dictionary.keys().next_back(), Some(&TileKey(59)));
}

#[test]
fn too_many_distinct_tiles_is_an_error() {
    let mut map = GridMap::new(Coord3::new(256, 256, 1), vec![]);
    for (i, tile) in map.grid.tiles_mut().iter_mut().enumerate() {
        let mut prefab = Prefab::from_path("/obj/thing");
        prefab.vars.insert("id".into(), Constant::Float(i as f32));
        tile.prefabs = vec![prefab];
    }
    assert!(matches!(assign_keys(&map), Err(MapError::OutOfKeys)));
}
