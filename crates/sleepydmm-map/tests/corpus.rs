//! Tests on every map in an Aurora checkout. Skipped unless `SLEEPYDMM_AURORA_DIR` is set.
//!
//! - Round-trip: fails if any map changes functionally. Text changes are allowed but printed; run
//!   with `--nocapture` to see them.
//! - One-tile edit: the saved diff touches only the lines that edit needs.

use std::path::{Path, PathBuf};

use sleepydmm_map::roundtrip::roundtrip_file;
use sleepydmm_map::{Coord3, GridMap, Prefab, Transaction, ValueSpellings, diff_tiles};

fn aurora_maps() -> Option<Vec<PathBuf>> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR") else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping corpus test");
        return None;
    };
    let maps_dir = PathBuf::from(aurora).join("maps");

    let mut maps: Vec<PathBuf> = walkdir::WalkDir::new(&maps_dir)
        .into_iter()
        .map(|e| e.unwrap().into_path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.ends_with(".dmm") && !name.ends_with(".mapmanipout.dmm")
        })
        .collect();
    maps.sort();
    assert!(!maps.is_empty(), "no maps under {}", maps_dir.display());
    Some(maps)
}

#[test]
fn aurora_maps_round_trip_losslessly() {
    let Some(maps) = aurora_maps() else {
        return;
    };

    let mut lossy = Vec::new();
    let mut identical = 0;
    let mut lines_changed = 0;
    for map in &maps {
        if let Some(problem) = check_without_spellings(map) {
            lossy.push(problem);
        }
        let (report, _) = roundtrip_file(map).unwrap_or_else(|e| panic!("{}: {e}", map.display()));
        if !report.is_lossless() {
            lossy.push(format!(
                "{}: {} tiles differ",
                map.display(),
                report.changed_tiles
            ));
        }
        if report.is_identical() {
            identical += 1;
        } else {
            lines_changed += report.lines_added + report.lines_removed;
            println!(
                "{}: +{} -{}",
                map.display(),
                report.lines_added,
                report.lines_removed
            );
        }
    }
    println!(
        "{} maps, {identical} identical, {lines_changed} changed lines in total",
        maps.len()
    );
    assert!(lossy.is_empty(), "lossy round-trips:\n{}", lossy.join("\n"));
}

/// Saves the map with every value written by `format_value` (no source spellings) and checks it
/// reads back the same. Spellings make the normal round-trip identical, which would otherwise hide
/// `format_value` bugs.
fn check_without_spellings(path: &std::path::Path) -> Option<String> {
    let mut map = GridMap::from_file(path).unwrap();
    map.value_spellings = ValueSpellings::default();
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("saved.dmm");
    map.save(&saved).unwrap();
    let reloaded = GridMap::from_file(&saved)
        .unwrap_or_else(|e| panic!("{} saved without spellings: {e}", path.display()));
    let diff = diff_tiles(&map, &reloaded);
    (!diff.is_empty()).then(|| {
        format!(
            "{} (without spellings): {} tiles differ",
            path.display(),
            diff.changed.len()
        )
    })
}

/// Puts a new obj on the middle tile of z-level 1 of every map, saves, and checks the text diff:
/// at most the tile's old grid line goes, and at most one new dictionary entry and one grid line
/// come in. Anything more means key assignment renamed keys it did not need to.
#[test]
fn aurora_maps_one_tile_edit_has_minimal_diff() {
    let Some(maps) = aurora_maps() else {
        return;
    };
    let mut problems = Vec::new();
    for path in &maps {
        if let Some(problem) = check_one_tile_edit(path) {
            problems.push(problem);
        }
    }
    println!("{} maps edited", maps.len());
    assert!(
        problems.is_empty(),
        "edits with bad diffs:
{}",
        problems.join(
            "
"
        )
    );
}

fn check_one_tile_edit(path: &Path) -> Option<String> {
    let original = std::fs::read_to_string(path).unwrap();
    let mut map = GridMap::from_file(path).unwrap();
    let size = map.size();
    let coord = Coord3::new((size.x + 1) / 2, (size.y + 1) / 2, 1);
    let mut prefabs = map.grid().get(coord).unwrap().prefabs.clone();
    prefabs.insert(0, Prefab::from_path("/obj/sleepydmm_corpus_test"));
    let entry_lines = dictionary_entry_lines(&prefabs);
    let mut tx = Transaction::new();
    tx.set_tile(coord, prefabs);
    map.apply(tx).unwrap();

    let saved = map.to_tgm_string().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let saved_path = dir.path().join("edited.dmm");
    std::fs::write(&saved_path, &saved).unwrap();
    let reloaded = GridMap::from_file(&saved_path).unwrap();
    if !diff_tiles(&map, &reloaded).is_empty() {
        return Some(format!("{}: edit does not reload", path.display()));
    }

    let diff = similar::TextDiff::from_lines(original.as_str(), saved.as_str());
    let (mut removed, mut added) = (0, 0);
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Delete => removed += 1,
            similar::ChangeTag::Insert => added += 1,
            similar::ChangeTag::Equal => {}
        }
    }
    (removed > 1 || added > entry_lines + 1).then(|| {
        format!(
            "{}: -{removed} +{added} lines (expected at most -1 +{})",
            path.display(),
            entry_lines + 1
        )
    })
}

/// How many lines a dictionary entry with these prefabs takes in TGM: the key line, one line per
/// prefab, and for prefabs with vars one line per var plus the closing brace.
fn dictionary_entry_lines(prefabs: &[Prefab]) -> usize {
    1 + prefabs
        .iter()
        .map(|p| {
            1 + if p.vars.is_empty() {
                0
            } else {
                p.vars.len() + 1
            }
        })
        .sum::<usize>()
}
