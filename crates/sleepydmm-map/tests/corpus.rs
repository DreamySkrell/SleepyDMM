//! Round-trips every map in an Aurora checkout. Skipped unless `SLEEPYDMM_AURORA_DIR` is set.
//!
//! Fails if any map changes functionally. Text changes (SpacemanDMM reformatting var values) are
//! allowed but printed; run with `--nocapture` to see them.

use std::path::PathBuf;

use sleepydmm_map::roundtrip::roundtrip_file;
use sleepydmm_map::{GridMap, ValueSpellings, diff_tiles};

#[test]
fn aurora_maps_round_trip_losslessly() {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR") else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping corpus test");
        return;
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
