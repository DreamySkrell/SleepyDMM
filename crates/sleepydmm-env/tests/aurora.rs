//! Loads Aurora's codebase and checks that a map's atoms resolve to sprites. Skipped unless
//! `SLEEPYDMM_AURORA_DIR` is set. For every map at once, use `sleepydmm env-check`.

use std::path::PathBuf;

use sleepydmm_env::{CodebaseConfig, Environment, SpriteAtlas, SpriteSlot, check_prefabs};
use sleepydmm_map::{GridMap, Prefab};

#[test]
fn aurora_environment() -> eyre::Result<()> {
    let Some(aurora) = std::env::var_os("SLEEPYDMM_AURORA_DIR").map(PathBuf::from) else {
        eprintln!("SLEEPYDMM_AURORA_DIR not set, skipping Aurora environment test");
        return Ok(());
    };
    let dme = aurora.join("aurorastation.dme");
    let env = Environment::load(&dme)?;
    eprintln!("loaded in {:.2?}", env.load_time);
    assert!(env.stats().types > 30_000);
    assert_eq!(env.default_turf().as_deref(), Some("/turf/space"));
    assert_eq!(env.default_area().as_deref(), Some("/area/space"));
    let config = CodebaseConfig::for_dme(&dme).unwrap();
    assert_eq!(config.name, "Aurora");
    // Preset filters name types the codebase has.
    for filter in &config.filters {
        for path in &filter.paths {
            assert!(
                env.find(path).is_some(),
                "filter {}: no {path}",
                filter.name
            );
        }
    }

    // Go to definition: a real file, at a line that declares the type.
    let (file, line) = env
        .definition(env.find("/turf/simulated/floor").unwrap())
        .unwrap();
    eprintln!(
        "/turf/simulated/floor is defined at {}:{line}",
        file.display()
    );
    let code = std::fs::read_to_string(&file)?;
    let declaration = code.lines().nth(line as usize - 1).unwrap_or_default();
    assert!(
        declaration.contains("floor"),
        "line {line} is {declaration:?}"
    );

    let mut sprites = SpriteAtlas::new(env.root_dir(), 4096);
    let floor = env.render_vars(&Prefab::from_path("/turf/simulated/floor"));
    assert!(floor.icon.is_some());
    assert!(matches!(sprites.slot(&floor), SpriteSlot::Sprite(_)));

    let map =
        GridMap::from_file(&aurora.join("maps/away/scenarios/cryo_outpost/cryo_outpost.dmm"))?;
    let prefabs = map.grid().tiles().iter().flat_map(|tile| &tile.prefabs);
    let report = check_prefabs(&env, &mut sprites, prefabs);
    eprintln!(
        "{} prefabs: {} drawn, {} no icon, {} placeholders",
        report.prefabs,
        report.drawn,
        report.no_icon,
        report.placeholders()
    );
    assert!(
        report.unknown_types.is_empty(),
        "{:?}",
        report.unknown_types
    );
    assert!(report.bad_icons.is_empty(), "{:?}", report.bad_icons);
    // Allow the odd missing state (map data can be stale), but nearly everything must draw.
    assert!(report.drawn * 100 >= report.prefabs * 98);
    Ok(())
}
