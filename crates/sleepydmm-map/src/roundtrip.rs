//! Load a map, save it, and report what changed. Used by the CLI and the corpus test.

use std::path::Path;

use similar::{ChangeTag, TextDiff};

use crate::{GridMap, MapError, assign_keys, diff_tiles};

/// How many changed lines [`RoundtripReport::sample`] keeps.
const SAMPLE_LINES: usize = 12;

#[derive(Debug, Clone)]
pub struct RoundtripReport {
    pub tiles: usize,
    pub keys_before: usize,
    pub keys_after: usize,
    pub key_length_before: u8,
    pub key_length_after: u8,
    /// Tiles whose prefabs differ after saving and re-loading. Anything but 0 is a bug.
    pub changed_tiles: usize,
    pub lines_added: usize,
    pub lines_removed: usize,
    /// The first few changed lines, prefixed with `-` or `+`.
    pub sample: Vec<String>,
    /// The first few tiles that differ after re-loading: coordinate, prefabs before and after.
    pub lossy_sample: Vec<String>,
}

impl RoundtripReport {
    /// True if the saved file is functionally identical to the original.
    pub fn is_lossless(&self) -> bool {
        self.changed_tiles == 0
    }

    /// True if the saved file is byte-for-byte identical in its lines.
    pub fn is_identical(&self) -> bool {
        self.lines_added == 0 && self.lines_removed == 0
    }
}

/// Loads `path`, saves it to text, re-loads that text, and compares.
///
/// Returns the report and the saved text. Does not modify `path`.
pub fn roundtrip_file(path: &Path) -> Result<(RoundtripReport, String), MapError> {
    let original_bytes = std::fs::read(path).map_err(|e| MapError::io(path, e))?;
    let original = String::from_utf8_lossy(&original_bytes);

    let map = GridMap::from_file(path)?;
    let keys = assign_keys(&map)?;
    let saved = map.to_tgm_string()?;

    let dir = tempfile::tempdir().map_err(|e| MapError::io(path, e))?;
    let saved_path = dir.path().join("roundtrip.dmm");
    std::fs::write(&saved_path, &saved).map_err(|e| MapError::io(&saved_path, e))?;
    let reloaded = GridMap::from_file(&saved_path)?;
    let tile_diff = diff_tiles(&map, &reloaded);

    let mut lines_added = 0;
    let mut lines_removed = 0;
    let mut sample = Vec::new();
    let text_diff = TextDiff::from_lines(original.as_ref(), saved.as_str());
    for change in text_diff.iter_all_changes() {
        let sign = match change.tag() {
            ChangeTag::Equal => continue,
            ChangeTag::Delete => {
                lines_removed += 1;
                '-'
            }
            ChangeTag::Insert => {
                lines_added += 1;
                '+'
            }
        };
        if sample.len() < SAMPLE_LINES {
            sample.push(format!("{sign}{}", change.value().trim_end()));
        }
    }

    let lossy_sample = tile_diff
        .changed
        .iter()
        .take(SAMPLE_LINES)
        .map(|&coord| {
            let show = |m: &GridMap| {
                let prefabs = &m.grid().get(coord).expect("coord in both maps").prefabs;
                prefabs
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "{coord}
      before: {}
      after:  {}",
                show(&map),
                show(&reloaded)
            )
        })
        .collect();

    let report = RoundtripReport {
        tiles: map.grid().len(),
        keys_before: map.source_dictionary.len(),
        keys_after: keys.dictionary.len(),
        key_length_before: map.key_length,
        key_length_after: keys.key_length,
        changed_tiles: tile_diff.changed.len()
            + usize::from(tile_diff.size_before != tile_diff.size_after),
        lines_added,
        lines_removed,
        sample,
        lossy_sample,
    };
    Ok((report, saved))
}
