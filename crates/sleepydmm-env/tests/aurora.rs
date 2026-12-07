//! Loads Aurora's codebase and checks that a map's atoms resolve to sprites. Skipped unless
//! `SLEEPYDMM_AURORA_DIR` is set. For every map at once, use `sleepydmm env-check`.

use std::path::PathBuf;

use sleepydmm_env::{
    AccessIds, CodebaseConfig, Environment, SpriteAtlas, SpriteSlot, check_prefabs,
};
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

    // Types marked with ABSTRACT_TYPE(), not their subtypes.
    let marker = "/obj/effect/map_effect/marker/airlock";
    assert!(env.is_abstract(marker));
    assert!(!env.is_abstract("/turf/simulated/floor"));
    let abstract_types: Vec<&str> = env
        .types()
        .map(|id| env.path(id))
        .filter(|path| env.is_abstract(path))
        .collect();
    eprintln!("{} abstract types", abstract_types.len());
    let subtypes = env.children(env.find(marker).unwrap());
    assert!(
        subtypes
            .iter()
            .any(|&child| !env.is_abstract(env.path(child)))
    );
    assert!(abstract_types.len() > 20);

    // Access datums: every id once, each with a description.
    let access = AccessIds::load(&env, config.access.as_ref().unwrap());
    eprintln!("{} access datums", access.all().len());
    assert!(access.all().len() > 50);
    let paramedic = access.get(67).unwrap();
    assert_eq!(paramedic.path, "/datum/access/horizon/paramedic");
    assert_eq!(paramedic.desc, "Paramedic Equipment");
    let mut ids: Vec<i32> = access.all().iter().map(|datum| datum.id).collect();
    ids.sort();
    let count = ids.len();
    ids.dedup();
    assert_eq!(ids.len(), count, "access ids are unique");
    assert!(
        access
            .all()
            .iter()
            .all(|datum| !env.is_abstract(&datum.path))
    );

    // Map comments name a type the codebase has, with its size var.
    let comments = config.doc_comments.as_ref().unwrap();
    for path in &comments.types {
        let id = env.find(path).unwrap_or_else(|| panic!("no {path}"));
        assert!(env.type_var(id, &comments.size_var).constant().is_some());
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
