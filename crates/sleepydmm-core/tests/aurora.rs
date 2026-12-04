//! Editing features checked against Aurora's codebase and maps. Skipped unless
//! `SLEEPYDMM_AURORA_DIR` is set.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sleepydmm_core::autoconnect::{PipeSkip, Scope, autopipe, autowire, cable_markers};
use sleepydmm_core::env::{Autowire, CodebaseConfig, Environment, VarValue};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction, diff_maps};
use sleepydmm_core::var_edit::{sanitize, sanitized};
use sleepydmm_core::view::{AtomFilter, Visibility};

fn aurora_maps(aurora: &Path) -> Vec<PathBuf> {
    let mut maps: Vec<PathBuf> = walkdir::WalkDir::new(aurora.join("maps"))
        .into_iter()
        .map(|e| e.unwrap().into_path())
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.ends_with(".dmm") && !name.ends_with(".mapmanipout.dmm")
        })
        .collect();
    maps.sort();
    maps
}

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
    let maps = aurora_maps(&aurora);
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

/// Runs autopipe and autowire over every Aurora map and reports what they would change: finished
/// maps have no cable markers, but their real 4-way manifolds count as markers, so what changes
/// are those that don't have all four sides connected. Running again must change nothing more.
#[test]
fn aurora_autoconnect() -> eyre::Result<()> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora autopipe test");
        return Ok(());
    };
    let env = Environment::load(&aurora.join("aurorastation.dme"))?;
    let config = CodebaseConfig::for_dme(env.dme()).expect("Aurora has a config");
    let pipes = config.autopipe.as_ref().expect("Aurora autopipes");
    let wires = config.autowire.as_ref().expect("Aurora autowires");
    // The config names types the codebase has.
    for rule in &pipes.ports {
        for path in &rule.types {
            assert!(env.find(path).is_some(), "no type {path}");
        }
    }
    let route = wires.route.as_ref().expect("Aurora routes cables");
    for path in std::iter::once(&wires.cable)
        .chain(&wires.apcs)
        .chain(route.costs.iter().flat_map(|rule| &rule.types))
        .chain(&route.avoid)
    {
        assert!(env.find(path).is_some(), "no type {path}");
    }
    assert_eq!(cable_markers(&env, wires).len(), 8, "one marker per colour");
    check_aurora_cables(&env, wires)?;

    let (visibility, atom_filter) = (Visibility::new(), AtomFilter::Off);
    let scope = Scope {
        tiles: None,
        visibility: &visibility,
        atom_filter: &atom_filter,
    };
    let mut totals = [0; 3];
    for path in aurora_maps(&aurora) {
        let mut map = GridMap::from_file(&path)?;
        let before = map.clone();
        let outcome = autopipe(&map, &env, pipes, &scope, &PipeSkip::default());
        totals[0] += outcome.replaced;
        totals[1] += outcome.unresolved.len();
        totals[2] += autowire(&map, &env, wires, &scope, &BTreeSet::new()).replaced;
        if outcome.transaction.is_empty() {
            continue;
        }
        let undo = map.apply(outcome.transaction)?.inverse;
        eprint!(
            "{}
{}",
            path.strip_prefix(&aurora).unwrap_or(&path).display(),
            diff_maps(&before, &map)
        );
        let again = autopipe(&map, &env, pipes, &scope, &PipeSkip::default());
        assert!(again.transaction.is_empty(), "a second run changes more");
        map.apply(undo)?;
        assert_eq!(map.grid(), before.grid());
    }
    eprintln!(
        "autopipe: {} replaced, {} unresolved; autowire: {} replaced",
        totals[0], totals[1], totals[2]
    );
    Ok(())
}

/// A row of three tiles per cable colour, with a marker between a marker and a cable of the base
/// type (red, its direction set by `icon_state`): Aurora's own types must come out.
fn check_aurora_cables(env: &Environment, wires: &Autowire) -> eyre::Result<()> {
    let floor = vec![
        Prefab::from_path("/turf/space"),
        Prefab::from_path("/area/space"),
    ];
    let with = |atom: Prefab| {
        let mut prefabs = vec![atom];
        prefabs.extend(floor.clone());
        prefabs
    };
    let (visibility, atom_filter) = (Visibility::new(), AtomFilter::Off);
    let scope = Scope {
        tiles: None,
        visibility: &visibility,
        atom_filter: &atom_filter,
    };
    for color in [
        "red", "yellow", "green", "blue", "pink", "orange", "cyan", "white",
    ] {
        let marker = Prefab::from_path(format!("/obj/structure/cable/{color}/autowire"));
        let mut west = Prefab::from_path("/obj/structure/cable");
        west.vars
            .insert("icon_state".to_owned(), Constant::string("4-8"));
        let mut map = GridMap::new(Coord3::new(3, 1, 1), floor.clone());
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), with(west));
        tx.set_tile(Coord3::new(2, 1, 1), with(marker.clone()));
        tx.set_tile(Coord3::new(3, 1, 1), with(marker));
        map.apply(tx)?;
        let outcome = autowire(&map, env, wires, &scope, &BTreeSet::new());
        assert_eq!(outcome.replaced, 2, "{color}: {:?}", outcome.unresolved);
        map.apply(outcome.transaction)?;
        let path = |x| {
            map.grid().get(Coord3::new(x, 1, 1)).unwrap().prefabs[0]
                .path
                .clone()
        };
        // Only the red marker joins the red cable to its west.
        let middle = match color {
            "red" => "straight/east_west",
            _ => "knot/east",
        };
        assert_eq!(path(2), format!("/obj/structure/cable/{color}/{middle}"));
        assert_eq!(path(3), format!("/obj/structure/cable/{color}/knot/west"));
    }
    Ok(())
}
