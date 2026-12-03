//! Checking that map instances can be drawn: which types are unknown, which icons or states are
//! missing, and which render vars aren't compile-time constants.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use sleepydmm_map::Prefab;

use crate::environment::Environment;
use crate::icons::SpriteError;
use crate::sprites::{SpriteAtlas, SpriteSlot};

/// What [`check_prefabs`] found. Each map is a problem and the types it was seen on.
#[derive(Debug, Default)]
pub struct CheckReport {
    /// Distinct prefabs checked.
    pub prefabs: usize,
    /// Prefabs drawn with their own sprite.
    pub drawn: usize,
    /// Prefabs with no icon (drawn as nothing).
    pub no_icon: usize,
    /// Types used in maps that the codebase doesn't have.
    pub unknown_types: BTreeSet<String>,
    /// Icon files that are missing or unreadable.
    pub bad_icons: BTreeMap<String, BTreeSet<String>>,
    /// `(icon, icon_state)` pairs where the icon has neither the state nor a `""` state.
    pub missing_states: BTreeMap<(String, String), BTreeSet<String>>,
    /// Render vars set to non-constant expressions, by var name.
    pub not_constant: BTreeMap<&'static str, BTreeSet<String>>,
}

impl CheckReport {
    /// Prefabs drawn as the placeholder.
    pub fn placeholders(&self) -> usize {
        self.prefabs - self.drawn - self.no_icon
    }
}

/// Resolves the sprite of every distinct prefab, packing each into `sprites`' atlas.
pub fn check_prefabs<'a>(
    env: &Environment,
    sprites: &mut SpriteAtlas,
    prefabs: impl IntoIterator<Item = &'a Prefab>,
) -> CheckReport {
    let mut report = CheckReport::default();
    // Prefab isn't Hash; its text form identifies it.
    let mut seen = HashSet::new();
    for prefab in prefabs {
        if !seen.insert(prefab.to_string()) {
            continue;
        }
        report.prefabs += 1;
        let vars = env.render_vars(prefab);
        if vars.unknown_type {
            report.unknown_types.insert(prefab.path.clone());
        }
        for &name in &vars.not_constant {
            report
                .not_constant
                .entry(name)
                .or_default()
                .insert(prefab.path.clone());
        }
        match sprites.slot(&vars) {
            SpriteSlot::Sprite(_) => report.drawn += 1,
            SpriteSlot::None => report.no_icon += 1,
            SpriteSlot::Placeholder(_, error) => {
                let icon = vars.icon.clone().unwrap_or_default();
                let types = match error {
                    SpriteError::BadIcon => report.bad_icons.entry(icon).or_default(),
                    SpriteError::MissingState => report
                        .missing_states
                        .entry((icon, vars.icon_state.clone()))
                        .or_default(),
                };
                types.insert(prefab.path.clone());
            }
        }
    }
    report
}
