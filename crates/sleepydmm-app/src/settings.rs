//! What the editor remembers between runs, kept by eframe's storage (a RON file in the user's
//! app data folder). eframe saves window and panel sizes itself; this is the rest.
//!
//! Every field has a default, so a file from an older or newer build still loads: missing fields
//! take their default and unknown ones are ignored.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sleepydmm_core::layout::PaneLayout;

/// How many recent environments are kept.
pub const RECENT_ENVS: usize = 10;
/// How many recent maps are kept; the Open Available Map window lists them.
pub const RECENT_MAPS: usize = 30;
/// How many of those File > Recent Maps lists.
pub const MENU_MAPS: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Most recent first.
    pub recent_envs: Vec<PathBuf>,
    /// Most recent first.
    pub recent_maps: Vec<PathBuf>,
    /// At startup (without `--dme`), load the last environment and the maps open at exit.
    pub reopen: bool,
    /// Maps open at exit in the first pane, in tab order.
    pub open_maps: Vec<PathBuf>,
    /// Those of each further pane.
    pub more_panes: Vec<Vec<PathBuf>>,
    /// How the panes are arranged (`PaneLayout::id`); empty in files from before layouts.
    pub pane_layout: String,
    /// Where the borders between panes are, as fractions of the width and the height.
    pub pane_split: (f32, f32),
    pub sanitize: bool,
    /// Ask GitHub once a day whether there is a newer release.
    pub check_updates: bool,
    /// When it was last asked, in seconds since 1970.
    pub last_update_check: u64,
    /// The latest release's tag, as it last answered.
    pub latest_release: Option<String>,
    pub multi_z: bool,
    /// Atoms are drawn as in game (View > Draw as in Game): walls, windows and tables smoothed,
    /// doors painted.
    pub smooth_walls: bool,
    /// The map is drawn as lit in game (View > Lighting).
    pub lighting: bool,
    /// Add picks the dir by the mouse's place in the tile.
    pub aim_dir: bool,
    /// The Circle tool's width, height and band.
    pub ellipse: [u32; 3],
    /// Screenshots are of the selection, not the whole z-level.
    pub screenshot_selection: bool,
    /// Screenshots are of 16 pixels a tile.
    pub screenshot_half: bool,
    /// Which z-levels screenshots are of (`Levels::id`); empty in files from before the choice.
    pub screenshot_levels: String,
    /// The environment tree shows visibility checkboxes.
    pub tree_checkboxes: bool,
    /// Filtering the environment tree greys out the types shown only for a matching subtype.
    pub tree_dim_unmatched: bool,
    pub search_by_area: bool,
    pub search_by_type: bool,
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
            more_panes: Vec::new(),
            pane_layout: String::new(),
            pane_split: (0.5, 0.5),
            sanitize: true,
            check_updates: true,
            last_update_check: 0,
            latest_release: None,
            multi_z: true,
            smooth_walls: true,
            lighting: false,
            aim_dir: false,
            ellipse: [7, 7, 1],
            screenshot_selection: false,
            screenshot_half: false,
            screenshot_levels: String::new(),
            tree_checkboxes: false,
            tree_dim_unmatched: true,
            search_by_area: false,
            search_by_type: false,
            vars: VarsView::default(),
            tree_text: 1.5,
            filters_text: 1.5,
            prefabs_text: 2.0,
            vars_text: 1.0,
            layout: 0,
        }
    }
}

impl Settings {
    /// The saved arrangement of panes. Files from before there was a choice had two side by side
    /// if they had maps in a second pane.
    pub fn saved_layout(&self) -> PaneLayout {
        PaneLayout::from_id(&self.pane_layout).unwrap_or_else(|| {
            if self.more_panes.iter().any(|maps| !maps.is_empty()) {
                PaneLayout::SideBySide
            } else {
                PaneLayout::Single
            }
        })
    }

    /// The recent environment a map belongs to: one in whose folder it is, the innermost if there
    /// are several, then the most recently used.
    pub fn env_of(&self, map: &Path) -> Option<&PathBuf> {
        let containing = self.recent_envs.iter().filter_map(|dme| {
            let folder = dme.parent().filter(|folder| map.starts_with(folder))?;
            Some((folder.components().count(), dme))
        });
        // `max_by_key` takes the last of equals, so look from the oldest.
        let mut found: Vec<_> = containing.collect();
        found.reverse();
        found
            .into_iter()
            .max_by_key(|&(depth, _)| depth)
            .map(|(_, dme)| dme)
    }

    /// The recent maps under an environment's folder, newest first.
    pub fn recent_maps_under<'a>(&'a self, root: &'a Path) -> impl Iterator<Item = &'a PathBuf> {
        self.recent_maps
            .iter()
            .filter(move |map| map.starts_with(root))
    }
}

/// The variables panel's view options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VarsView {
    pub modified_first: bool,
    pub hide_unmodified: bool,
    pub pins_first: bool,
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
            modified_first: false,
            hide_unmodified: false,
            pins_first: true,
            show_tmp: false,
            by_type: false,
            show_pins: true,
            pins: Vec::new(),
            name_fraction: 0.5,
        }
    }
}

/// Puts `path` first in a recent list, once, keeping at most `max`. Paths are compared without
/// case, as Windows does.
pub fn push_recent(list: &mut Vec<PathBuf>, path: &Path, max: usize) {
    let key = |p: &Path| p.to_string_lossy().to_lowercase();
    let wanted = key(path);
    list.retain(|p| key(p) != wanted);
    list.insert(0, path.to_owned());
    list.truncate(max);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_lists_put_the_newest_first_once() {
        let mut list = Vec::new();
        push_recent(&mut list, Path::new("D:/a.dmm"), 3);
        push_recent(&mut list, Path::new("D:/b.dmm"), 3);
        push_recent(&mut list, Path::new("D:/A.dmm"), 3);
        assert_eq!(list, [PathBuf::from("D:/A.dmm"), PathBuf::from("D:/b.dmm")]);
        for i in 0..20 {
            push_recent(&mut list, Path::new(&format!("D:/{i}.dmm")), 3);
        }
        assert_eq!(list.len(), 3);
        assert_eq!(list[0], PathBuf::from("D:/19.dmm"));
    }

    #[test]
    fn recent_maps_are_those_of_the_environment() {
        let settings = Settings {
            recent_maps: ["D:/one/b.dmm", "D:/two/c.dmm", "D:/one/maps/a.dmm"]
                .map(PathBuf::from)
                .to_vec(),
            ..Settings::default()
        };
        let found: Vec<_> = settings.recent_maps_under(Path::new("D:/one")).collect();
        assert_eq!(
            found,
            [Path::new("D:/one/b.dmm"), Path::new("D:/one/maps/a.dmm")]
        );
    }

    #[test]
    fn a_recent_map_belongs_to_the_innermost_latest_environment() {
        let settings = Settings {
            recent_envs: [
                "D:/one/new.dme",
                "D:/two/b.dme",
                "D:/one/old.dme",
                "D:/one/inner/c.dme",
            ]
            .map(PathBuf::from)
            .to_vec(),
            ..Settings::default()
        };
        let env = |map: &str| settings.env_of(Path::new(map)).cloned();
        assert_eq!(env("D:/one/maps/a.dmm"), Some("D:/one/new.dme".into()));
        assert_eq!(env("D:/one/inner/a.dmm"), Some("D:/one/inner/c.dme".into()));
        assert_eq!(env("D:/two/a.dmm"), Some("D:/two/b.dme".into()));
        assert_eq!(env("D:/three/a.dmm"), None);
    }

    #[test]
    fn a_saved_layout_comes_back() {
        let layout = |text: &str| ron::from_str::<Settings>(text).unwrap().saved_layout();
        assert_eq!(layout("()"), PaneLayout::Single);
        assert_eq!(layout(r#"(pane_layout: "grid")"#), PaneLayout::Grid);
        // From before layouts: two panes were side by side.
        assert_eq!(
            layout(r#"(more_panes: [["a.dmm"]])"#),
            PaneLayout::SideBySide
        );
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
