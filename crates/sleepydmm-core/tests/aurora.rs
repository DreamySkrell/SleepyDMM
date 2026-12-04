//! Editing features checked against Aurora's codebase and maps. Skipped unless
//! `SLEEPYDMM_AURORA_DIR` is set.

use std::path::PathBuf;

use sleepydmm_core::env::{Environment, VarValue};
use sleepydmm_core::map::{GridMap, Prefab};
use sleepydmm_core::var_edit::{sanitize, sanitized};

/// Aurora's own tests keep its maps sanitized, so sanitizing (on by default when saving) must
/// change none of them: if it did, it would disagree with Aurora about which vars equal their
/// type's value.
#[test]
fn aurora_maps_are_already_sanitized() -> eyre::Result<()> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora sanitize test");
        return Ok(());
    };
    let env = Environment::load(&aurora.join("aurorastation.dme"))?;
    let mut maps: Vec<PathBuf> = walkdir::WalkDir::new(aurora.join("maps"))
        .into_iter()
        .map(|e| e.unwrap().into_path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.ends_with(".dmm") && !name.ends_with(".mapmanipout.dmm")
        })
        .collect();
    maps.sort();
    let mut dirty = Vec::new();
    for path in &maps {
        let map = GridMap::from_file(path)?;
        let tx = sanitize(&map, &env);
        if tx.is_empty() {
            continue;
        }
        // Report a few of the vars it would drop.
        let mut examples = Vec::new();
        for tile in map.grid().tiles() {
            for prefab in &tile.prefabs {
                if let Some(clean) = sanitized(&env, prefab) {
                    let dropped: Vec<String> = prefab
                        .vars
                        .iter()
                        .filter(|(name, _)| !clean.vars.contains_key(*name))
                        .map(|(name, value)| format!("{name} = {value}"))
                        .collect();
                    let example = format!("{} {{{}}}", prefab.path, dropped.join("; "));
                    if !examples.contains(&example) {
                        examples.push(example);
                    }
                }
            }
        }
        examples.truncate(5);
        eprintln!(
            "{}: {} tiles\n    {}",
            path.strip_prefix(&aurora).unwrap_or(path).display(),
            tx.len(),
            examples.join("\n    ")
        );
        dirty.push(path.clone());
    }
    eprintln!("{} maps, {} would change", maps.len(), dirty.len());
    assert!(dirty.is_empty(), "{} maps would be sanitized", dirty.len());

    // And it does notice redundant vars on real prefabs: each type on the first map, given
    // its own values (strings, numbers, paths, lists...) for the vars it sets, is
    // sanitized back to the plain type.
    let map = GridMap::from_file(&maps[0])?;
    let mut checked = std::collections::HashSet::new();
    for prefab in map.grid().tiles().iter().flat_map(|tile| &tile.prefabs) {
        let Some(id) = env.find(&prefab.path) else {
            continue;
        };
        if !checked.insert(id) {
            continue;
        }
        let mut redundant = Prefab::from_path(&prefab.path);
        for name in env.var_names(id) {
            if let VarValue::Value(value) = env.type_var(id, name)
                && env.sets_var(id, name)
            {
                redundant.vars.insert(name.to_owned(), value.clone());
            }
        }
        if redundant.vars.is_empty() {
            continue;
        }
        assert_eq!(
            sanitized(&env, &redundant),
            Some(Prefab::from_path(&prefab.path)),
            "{redundant}"
        );
    }
    eprintln!(
        "{} types given redundant vars were sanitized back",
        checked.len()
    );
    assert!(!checked.is_empty());
    Ok(())
}
