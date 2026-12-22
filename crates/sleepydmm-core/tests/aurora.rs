//! Editing features checked against Aurora's codebase and maps. Skipped unless
//! `SLEEPYDMM_AURORA_DIR` is set.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use sleepydmm_core::Document;
use sleepydmm_core::autoconnect::{PipeSkip, Scope, autopipe, autowire, cable_markers};
use sleepydmm_core::clipboard::Clipboard;
use sleepydmm_core::env::{Autowire, CodebaseConfig, Environment, IconCache, VarValue};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction, diff_maps};
use sleepydmm_core::mapmanip;
use sleepydmm_core::orient::{Orientation, Reorienter, orient_map};
use sleepydmm_core::tile_edit::TileDefaults;
use sleepydmm_core::var_edit::{sanitize, sanitized};
use sleepydmm_core::view::{AtomFilter, Lighting, Visibility};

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
/// Every tile of every map, copied as text and pasted, is what it was.
#[test]
fn aurora_tiles_are_read_back_from_text() -> eyre::Result<()> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora clipboard test");
        return Ok(());
    };
    let maps = aurora_maps(&aurora);
    // Half the cores, each taking the next map.
    let threads = std::thread::available_parallelism()?.get().div_ceil(2);
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    while let Some(path) = maps.get(next.fetch_add(1, Ordering::Relaxed)) {
                        check_text_form(path)?;
                    }
                    Ok(())
                })
            })
            .collect();
        workers.into_iter().try_for_each(|w| w.join().unwrap())
    })
}

fn check_text_form(path: &Path) -> eyre::Result<()> {
    let defaults = TileDefaults {
        turf: Prefab::from_path("/turf/space"),
        area: Prefab::from_path("/area/space"),
    };
    let map = GridMap::from_file(path)?;
    let size = map.size();
    let mut pasted = GridMap::new(size, vec![defaults.turf.clone(), defaults.area.clone()]);
    for z in 1..=size.z {
        let tiles: Vec<Coord3> = (1..=size.x)
            .flat_map(|x| (1..=size.y).map(move |y| Coord3::new(x, y, z)))
            .collect();
        let text = Clipboard::copy(&map, &tiles, &Visibility::new())
            .unwrap()
            .to_text();
        let read = Clipboard::from_text(&text)?.unwrap();
        let paste = read.paste(&pasted, Coord3::new(1, 1, z), &defaults);
        pasted.apply(paste.transaction)?;
    }
    for (coord, tile) in map.grid().iter() {
        let read = &pasted.grid().get(coord).unwrap().prefabs;
        assert_eq!(read, &tile.prefabs, "{} {coord}", path.display());
    }
    Ok(())
}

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

/// The icon walls have until their material gives them one.
const PREVIEW_ICON: &str = "icons/turf/smooth/wall_preview.dmi";

/// Every wall and window on Aurora's maps whose type smooths is drawn smoothed: its icon (or its
/// material's) has the corner states. The reinforced wall gets its overlay, and window spawners are
/// drawn as what they spawn.
#[test]
fn aurora_walls_and_windows_are_smoothed() -> eyre::Result<()> {
    use sleepydmm_core::view::LookCache;
    use sleepydmm_core::view::smoothing::Smoother;

    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora smoothing test");
        return Ok(());
    };
    let env = Environment::load(&aurora.join("aurorastation.dme"))?;
    let config = CodebaseConfig::for_dme(env.dme()).unwrap();
    let rules = config.smoothing.clone().unwrap();
    let mut smoother = Smoother::new(Some(rules.clone()));
    let mut looks = LookCache::new(&env, 4096);
    let icons = looks.sprites_mut().icons();
    let flags = rules.flags.exact | rules.flags.subtypes;

    let mut smoothed = BTreeSet::new();
    let mut not_smoothed = BTreeSet::new();
    let start = std::time::Instant::now();
    for path in aurora_maps(&aurora) {
        let map = GridMap::from_file(&path)?;
        let size = map.size();
        for z in 1..=size.z {
            for y in 1..=size.y {
                for x in 1..=size.x {
                    let coord = Coord3::new(x, y, z);
                    let tile = map.grid().get(coord).unwrap();
                    for prefab in &tile.prefabs {
                        let spawners = rules.spawners.iter().flat_map(|s| &s.types);
                        if !rules
                            .types
                            .iter()
                            .chain(spawners)
                            .any(|t| prefab.path.starts_with(t.as_str()))
                        {
                            continue;
                        }
                        match smoother.smoothed(&env, icons, &map, coord, prefab) {
                            Some(_) => smoothed.insert(prefab.path.clone()),
                            None => not_smoothed.insert(prefab.path.clone()),
                        };
                    }
                }
            }
        }
    }
    eprintln!(
        "{} types smoothed, in {:?}; not smoothed: {not_smoothed:#?}",
        smoothed.len(),
        start.elapsed()
    );
    // Those not smoothed don't smooth in game either: they have no smoothing flags, or keep the
    // preview icon, which has no corner states, as their material has no icon. Spawners not drawn
    // as what they spawn make quarter windows.
    for path in &not_smoothed {
        let Some(id) = env.find(path) else { continue };
        if path.starts_with("/obj/effect/map_effect/window_spawner") {
            let single = env.type_var(id, "single_window").constant();
            assert!(!single.is_some_and(Constant::to_bool), "{path}");
            continue;
        }
        let value = env.type_var(id, "smoothing_flags").constant();
        let smooths = value.and_then(Constant::to_int).unwrap_or(0) & flags != 0;
        let icon = env.type_var(id, "icon").constant();
        let preview = icon.and_then(Constant::as_path_str) == Some(PREVIEW_ICON);
        assert!(
            !smooths || preview,
            "{path} smooths in game but isn't drawn smoothed"
        );
    }
    for path in [
        "/turf/simulated/wall",
        "/turf/simulated/wall/r_wall",
        "/turf/simulated/wall/shuttle/raider",
        "/turf/simulated/wall/shuttle/dark/cardinal/red",
        "/turf/simulated/wall/shuttle/scc_space_ship/cardinal",
        "/turf/unsimulated/wall/steel",
        "/obj/structure/window_frame",
        "/obj/structure/window/full/reinforced",
        "/obj/effect/map_effect/window_spawner/full/shuttle",
        "/obj/effect/map_effect/window_spawner/full/reinforced/grille/firedoor",
    ] {
        assert!(smoothed.contains(path), "{path}");
    }

    // A lone reinforced wall: its overlay under plasteel's corners, in plasteel's colour.
    let map = GridMap::new(
        Coord3::new(1, 1, 1),
        vec![
            Prefab::from_path("/turf/simulated/wall/r_wall"),
            Prefab::from_path("/area"),
        ],
    );
    let prefab = Prefab::from_path("/turf/simulated/wall/r_wall");
    let coord = Coord3::new(1, 1, 1);
    let look = smoother
        .smoothed(&env, icons, &map, coord, &prefab)
        .unwrap();
    let states: Vec<&str> = look.layers.iter().map(|l| l.icon_state.as_str()).collect();
    assert_eq!(states, ["reinf_over", "1-i", "2-i", "3-i", "4-i"]);
    assert_eq!(look.layers[1].icon, "icons/turf/smooth/composite_reinf.dmi");
    assert_eq!(look.material_color, Some([0x33, 0x33, 0x33]));

    // A lone window spawner with a grille: a frame, a grille and a window, drawn where the window is.
    let spawner = Prefab::from_path("/obj/effect/map_effect/window_spawner/full/reinforced/grille");
    let map = GridMap::new(
        Coord3::new(1, 1, 1),
        vec![spawner.clone(), Prefab::from_path("/area")],
    );
    let look = smoother
        .smoothed(&env, icons, &map, coord, &spawner)
        .unwrap();
    let mut icons: Vec<&str> = look.layers.iter().map(|l| l.icon.as_str()).collect();
    icons.dedup();
    assert_eq!(icons.len(), 3, "{icons:?}");
    assert_eq!(
        look.spawner_order.as_deref(),
        Some("/obj/structure/window/full/reinforced")
    );
    Ok(())
}

/// Every table and airlock on Aurora's maps is drawn as in game from states its icons have.
#[test]
fn aurora_tables_and_doors_are_drawn_as_in_game() -> eyre::Result<()> {
    use std::collections::BTreeMap;

    use sleepydmm_core::view::LookCache;
    use sleepydmm_core::view::door_paint::Painter;
    use sleepydmm_core::view::smoothing::Smoother;

    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora tables and doors test");
        return Ok(());
    };
    let env = Environment::load(&aurora.join("aurorastation.dme"))?;
    let config = CodebaseConfig::for_dme(env.dme()).unwrap();
    let mut smoother = Smoother::new(config.smoothing.clone());
    let mut painter = Painter::new(config.door_paint.clone());
    let mut looks = LookCache::new(&env, 4096);
    let icons = looks.sprites_mut().icons();

    // Type to how many are drawn, and the states missing from their icons.
    let mut drawn: BTreeMap<String, usize> = BTreeMap::new();
    let mut not_drawn = Vec::new();
    let mut missing = BTreeSet::new();
    for path in aurora_maps(&aurora) {
        let map = GridMap::from_file(&path)?;
        let size = map.size();
        for z in 1..=size.z {
            for y in 1..=size.y {
                for x in 1..=size.x {
                    let coord = Coord3::new(x, y, z);
                    for prefab in &map.grid().get(coord).unwrap().prefabs {
                        if not_drawn.contains(prefab) {
                            continue;
                        }
                        let layers = if prefab.path.starts_with("/obj/structure/table") {
                            smoother
                                .smoothed(&env, icons, &map, coord, prefab)
                                .map(|smoothed| smoothed.layers)
                        } else if prefab
                            .path
                            .starts_with("/obj/structure/machinery/door/airlock")
                        {
                            painter.painted(&env, icons, &map, coord, prefab)
                        } else {
                            continue;
                        };
                        let Some(layers) = layers else {
                            not_drawn.push(prefab.clone());
                            continue;
                        };
                        *drawn.entry(prefab.path.clone()).or_default() += 1;
                        for layer in layers {
                            if icons
                                .exact_sprite(&layer.icon, &layer.icon_state, layer.dir)
                                .is_none()
                            {
                                missing.insert((prefab.path.clone(), layer.icon, layer.icon_state));
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!(
        "{} table and airlock types drawn as in game ({} atoms); as they are: {:#?}",
        drawn.len(),
        drawn.values().sum::<usize>(),
        not_drawn
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    );
    assert!(missing.is_empty(), "missing states: {missing:#?}");
    // Those drawn as they are: flipped tables and racks.
    for prefab in &not_drawn {
        let flipped = env.instance_var(prefab, "flipped").constant();
        assert_ne!(flipped.and_then(Constant::to_int), Some(0), "{prefab}");
    }

    // A lone steel table: in game it is plastic (`table_mat`), drawn from the tables' icon in
    // plastic's colour.
    let one = |path: &str| {
        GridMap::new(
            Coord3::new(1, 1, 1),
            vec![Prefab::from_path(path), Prefab::from_path("/area")],
        )
    };
    let coord = Coord3::new(1, 1, 1);
    let table = Prefab::from_path("/obj/structure/table/steel");
    let layers = smoother
        .smoothed(&env, icons, &one(&table.path), coord, &table)
        .unwrap()
        .layers;
    let states: Vec<&str> = layers.iter().map(|l| l.icon_state.as_str()).collect();
    assert_eq!(states, ["solid_0"; 4]);
    assert_eq!(layers[0].icon, "icons/obj/structure/tables/table.dmi");
    // A plain airlock: closed, its frame, colour and fill in its colours.
    let door = Prefab::from_path("/obj/structure/machinery/door/airlock");
    let layers = painter
        .painted(&env, icons, &one(&door.path), coord, &door)
        .unwrap();
    let files: Vec<&str> = layers
        .iter()
        .map(|l| l.icon.rsplit('/').next().unwrap())
        .collect();
    assert_eq!(
        files,
        ["door.dmi", "frame_color.dmi", "color.dmi", "fill_color.dmi"]
    );
    assert!(layers.iter().all(|l| l.icon_state == "closed"));
    assert_eq!(layers[2].color, [0x90, 0x92, 0x99, 255]);
    Ok(())
}

/// Every Aurora map with a mapmanip config passes its checks and runs with a few seeds, as the
/// game would run it.
#[test]
fn aurora_mapmanip_configs_check_and_run() -> eyre::Result<()> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora mapmanip test");
        return Ok(());
    };
    let env = Environment::load(&aurora.join("aurorastation.dme"))?;
    let known = |path: &str| env.find(path).is_some();
    let maps: Vec<PathBuf> = aurora_maps(&aurora)
        .into_iter()
        .filter(|p| mapmanip::config_path(p).exists())
        .collect();
    assert!(maps.len() >= 10, "found only {} configs", maps.len());
    for path in &maps {
        let started = std::time::Instant::now();
        let map = GridMap::from_file(path)?;
        let dir = path.parent().unwrap();
        let config = mapmanip::read_config(&mapmanip::config_path(path))?;
        let problems = mapmanip::check(&map, dir, &config, &[], Some(&known));
        assert!(problems.is_empty(), "{}: {problems:#?}", path.display());
        let inserts = mapmanip::submap_inserts(&config).len();
        for seed in 0..4 {
            let options = mapmanip::Options {
                seed,
                ..mapmanip::Options::default()
            };
            let outcome = mapmanip::run(&map, dir, &config, &options)
                .map_err(|e| eyre::eyre!("{} (seed {seed}): {e}", path.display()))?;
            assert!(
                outcome.inserted.len() >= inserts,
                "{} (seed {seed}): {} inserted for {inserts} manipulations",
                path.display(),
                outcome.inserted.len()
            );
            for insertion in &outcome.inserted {
                assert!(insertion.variant < insertion.choices.len());
            }
        }
        eprintln!(
            "{}: {} manipulations, 4 runs in {:?}",
            path.strip_prefix(&aurora).unwrap().display(),
            config.len(),
            started.elapsed()
        );
    }
    Ok(())
}

/// Lighting of the Horizon: every deck worked out quickly, its fixtures found, its rooms mostly
/// lit (what is dark is engine rooms and far maintenance), and space fully lit.
#[test]
fn aurora_horizon_is_lit() -> eyre::Result<()> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora lighting test");
        return Ok(());
    };
    let env = Environment::load(&aurora.join("aurorastation.dme"))?;
    let config = CodebaseConfig::for_dme(env.dme()).expect("Aurora config");
    let rules = config.lighting.clone().expect("Aurora lighting rules");
    let doc = Document::open(&aurora.join("maps/sccv_horizon/sccv_horizon.dmm"))?;
    let size = doc.map().size();
    let mut lighting = Lighting::new(rules, config.pixel_offsets.clone());
    lighting.sync(&env, &doc);
    let mut lights = 0;
    for z in 1..=size.z {
        let start = std::time::Instant::now();
        lighting.prepare(&env, doc.map(), z);
        let took = start.elapsed();
        let mut dark = 0;
        let mut floors = 0;
        let mut space = 0;
        let mut dark_areas = std::collections::BTreeMap::new();
        for y in 1..=size.y {
            for x in 1..=size.x {
                let coord = Coord3::new(x, y, z);
                let tile = doc.map().grid().get(coord).unwrap();
                let light = lighting.tile_light(coord).unwrap();
                if tile.prefabs.iter().any(|p| p.path == "/area/space") {
                    assert_eq!(light, [1.0; 3], "space at {coord:?}");
                    space += 1;
                } else if tile.prefabs.iter().any(|p| p.path.starts_with("/turf/simulated/floor"))
                    // Holodeck sources are copied to the holodeck in game, never lit where they are.
                    && !tile.prefabs.iter().any(|p| p.path.starts_with("/area/horizon/holodeck"))
                {
                    floors += 1;
                    if light.iter().all(|&c| c < 0.05) {
                        dark += 1;
                        let area = tile
                            .prefabs
                            .iter()
                            .find(|p| p.path.starts_with("/area"))
                            .unwrap();
                        *dark_areas.entry(area.path.clone()).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut worst: Vec<_> = dark_areas.into_iter().collect();
        worst.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        eprintln!("darkest areas: {:?}", &worst[..worst.len().min(8)]);
        let count = lighting.lights(z).len();
        lights += count;
        eprintln!(
            "z{z}: {count} lights, {floors} floor tiles ({dark} dark), {space} space, {took:?}"
        );
        assert!(took.as_secs_f32() < 2.0, "z{z} took {took:?}");
        if floors > 1000 {
            assert!(
                dark * 10 < floors,
                "z{z}: {dark} of {floors} floor tiles dark"
            );
        }
    }
    assert!(lights > 500, "{lights} lights");
    Ok(())
}

/// Every map turned four times, or mirrored twice, is as it was; every type a turn makes exists.
/// What the turns note is printed, for a look at what mappers will be asked to check.
#[test]
fn aurora_maps_turn_and_flip_back() -> eyre::Result<()> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora orient test");
        return Ok(());
    };
    let env = Environment::load(&aurora.join("aurorastation.dme"))?;
    let config = CodebaseConfig::for_dme(env.dme()).expect("Aurora config");
    let mut icons = IconCache::new(env.root_dir());
    let mut reorienter = Reorienter::new(&env, &config.orient, &config.pixel_offsets, &mut icons);
    let lights: Vec<String> = (config.pixel_offsets.iter())
        .filter(|rule| !rule.offsets.is_empty())
        .flat_map(|rule| rule.types.clone())
        .collect();
    let mut broken: BTreeMap<String, usize> = BTreeMap::new();
    let mut missing: BTreeSet<String> = BTreeSet::new();
    let mut notes: BTreeMap<String, usize> = BTreeMap::new();
    let started = std::time::Instant::now();
    for path in aurora_maps(&aurora) {
        let map = GridMap::from_file(&path)?;
        for (orientation, times) in [
            (Orientation::CLOCKWISE, 4),
            (Orientation::FLIP_HORIZONTAL, 2),
        ] {
            let mut doc = Document::new(map.clone());
            for _ in 0..times {
                let (tx, report) = orient_map(doc.map(), orientation, &mut reorienter);
                doc.apply("turn", tx)?;
                for (note, tiles) in report.check {
                    *notes.entry(note).or_default() += tiles.len();
                }
                for tile in doc.map().grid().tiles() {
                    for prefab in &tile.prefabs {
                        if env.find(&prefab.path).is_none() {
                            missing.insert(prefab.path.clone());
                        }
                    }
                }
            }
            // Compared as the game reads them: a var set to its type's value (some maps have
            // them) may go, as may `dir` and offsets set to null, or to BYOND's values on types
            // the code lacks. Lights' offsets aren't compared: the game sets them by dir.
            let clean = |p: &Prefab| {
                let mut p = sanitized(&env, p).unwrap_or_else(|| p.clone());
                let known = env.find(&p.path).is_some();
                let light = lights.iter().any(|base| p.path.starts_with(base.as_str()));
                for (var, builtin) in [("dir", 2), ("pixel_x", 0), ("pixel_y", 0)] {
                    let value = p.vars.get(var);
                    let null = value.is_some_and(|v| *v == Constant::Null(None));
                    let builtin = !known && value.and_then(Constant::to_int) == Some(builtin);
                    if null || builtin || (light && var != "dir") {
                        p.vars.shift_remove(var);
                    }
                }
                p
            };
            for ((_, before), (_, after)) in map.grid().iter().zip(doc.map().grid().iter()) {
                for (a, b) in before.prefabs.iter().zip(&after.prefabs) {
                    if clean(a) != clean(b) {
                        *broken
                            .entry(format!("{}: {a} -> {b}", orientation.name()))
                            .or_default() += 1;
                    }
                }
            }
        }
    }
    eprintln!("took {:?}", started.elapsed());
    let mut notes: Vec<_> = notes.into_iter().collect();
    notes.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    eprintln!("{} kinds of note; most common:", notes.len());
    for (note, count) in notes.iter().take(40) {
        eprintln!("  {count:6} {note}");
    }
    let mut broken: Vec<_> = broken.into_iter().collect();
    broken.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (what, count) in broken.iter().take(40) {
        eprintln!("not back: {count:6} {what}");
    }
    // Types the maps have but the code doesn't stay as they are; a turn mustn't make new ones.
    let unknown_before: BTreeSet<String> = aurora_maps(&aurora)
        .iter()
        .flat_map(|p| GridMap::from_file(p).ok())
        .flat_map(|m| {
            m.grid()
                .tiles()
                .iter()
                .flat_map(|t| t.prefabs.iter().map(|p| p.path.clone()))
                .collect::<Vec<_>>()
        })
        .filter(|p| env.find(p).is_none())
        .collect();
    let made: Vec<_> = missing.difference(&unknown_before).collect();
    assert!(made.is_empty(), "turns made types the code lacks: {made:?}");
    assert!(
        broken.is_empty(),
        "{} kinds of atom don't come back",
        broken.len()
    );
    Ok(())
}
