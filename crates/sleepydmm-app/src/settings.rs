//! What the editor remembers between runs, kept by eframe's storage (a RON file in the user's
//! app data folder). eframe saves window and panel sizes itself; this is the rest.
//!
//! Every field has a default, so a file from an older or newer build still loads: missing fields
//! take their default and unknown ones are ignored.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How many recent environments and maps are kept.
pub const RECENT_MAX: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Most recent first.
    pub recent_envs: Vec<PathBuf>,
    /// Most recent first.
    pub recent_maps: Vec<PathBuf>,
    /// At startup (without `--dme`), load the last environment and the maps open at exit.
    pub reopen: bool,
    /// Maps open at exit, in tab order.
    pub open_maps: Vec<PathBuf>,
    pub sanitize: bool,
    pub multi_z: bool,
    /// Visibility rules: toggled paths and whether they are hidden.
    pub hidden: Vec<(String, bool)>,
    /// The environment tree shows visibility checkboxes.
    pub tree_checkboxes: bool,
    pub search_by_area: bool,
    pub vars: VarsView,
    /// Text scales of the environment tree, prefabs and variables panels.
    pub tree_text: f32,
    pub filters_text: f32,
    pub prefabs_text: f32,
    pub vars_text: f32,
    /// Salts the panel ids (Window > Reset Layout bumps it), so eframe's saved panel sizes match.
    pub layout: u32,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            recent_envs: Vec::new(),
            recent_maps: Vec::new(),
            reopen: true,
            open_maps: Vec::new(),
            sanitize: true,
            multi_z: true,
            // Areas are usually placed last, so they start hidden.
            hidden: vec![("/area".to_owned(), true)],
            tree_checkboxes: false,
            search_by_area: false,
            vars: VarsView::default(),
            tree_text: 1.5,
            filters_text: 1.5,
            prefabs_text: 2.0,
            vars_text: 1.0,
            layout: 0,
        }
    }
}

/// The variables panel's view options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VarsView {
    pub modified_only: bool,
    pub show_tmp: bool,
    pub by_type: bool,
    pub show_pins: bool,
    /// Vars listed first.
    pub pins: Vec<String>,
    /// Share of the list's width taken by the name column.
    pub name_fraction: f32,
}

impl Default for VarsView {
    fn default() -> VarsView {
        VarsView {
            modified_only: false,
            show_tmp: false,
            by_type: false,
            show_pins: true,
            pins: Vec::new(),
            name_fraction: 0.5,
        }
    }
}

/// Puts `path` first in a recent list, once, keeping at most [`RECENT_MAX`]. Paths are compared
/// without case, as Windows does.
pub fn push_recent(list: &mut Vec<PathBuf>, path: &Path) {
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let wanted = key(path);
    list.retain(|p| key(p) != wanted);
    list.insert(0, path.to_owned());
    list.truncate(RECENT_MAX);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_lists_put_the_newest_first_once() {
        let mut list = Vec::new();
        push_recent(&mut list, Path::new("D:/a.dmm"));
        push_recent(&mut list, Path::new("D:/b.dmm"));
        push_recent(&mut list, Path::new("D:/A.dmm"));
        assert_eq!(list, [PathBuf::from("D:/A.dmm"), PathBuf::from("D:/b.dmm")]);
        for i in 0..20 {
            push_recent(&mut list, Path::new(&format!("D:/{i}.dmm")));
        }
        assert_eq!(list.len(), RECENT_MAX);
        assert_eq!(list[0], PathBuf::from("D:/19.dmm"));
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let settings: Settings = ron::from_str("(sanitize: false, unknown: 3)").unwrap();
        assert!(!settings.sanitize);
        assert!(settings.reopen);
        assert_eq!(settings.vars, VarsView::default());
        let text = ron::to_string(&settings).unwrap();
        assert_eq!(ron::from_str::<Settings>(&text).unwrap(), settings);
    }
}
