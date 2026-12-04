//! Core features that need a loaded codebase: var rows and the look cache.

use sleepydmm_core::env::{Environment, PLACEHOLDER_SIZE};
use sleepydmm_core::inspect::{NOT_CONSTANT, prefab_vars};
use sleepydmm_core::map::{Constant, Prefab};
use sleepydmm_core::tile_edit::TileDefaults;
use sleepydmm_core::view::LookCache;

const CODE: &str = r#"
/obj/lamp
	name = "lamp"
	icon = 'icons/missing.dmi'
	layer = 3
	var/brightness = 4
	var/tmp/flicker = 0
	var/const/MAX_BRIGHTNESS = 10
	var/static/lamps = 0

/var/global_lamps = 0

/obj/lamp/bright
	brightness = 8

/obj/lamp/computed
	brightness = rand(1, 2)

/obj/invisible
"#;

struct Fixture {
    _dir: tempfile::TempDir,
    env: Environment,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("test.dme"), "#include \"code.dm\"\n").unwrap();
    std::fs::write(dir.path().join("code.dm"), CODE).unwrap();
    let env = Environment::load(&dir.path().join("test.dme")).unwrap();
    Fixture { _dir: dir, env }
}

#[test]
fn var_rows() {
    let fixture = fixture();
    let env = &fixture.env;
    let row = |prefab: &Prefab, name: &str| {
        prefab_vars(env, prefab)
            .into_iter()
            .find(|row| row.name == name)
            .unwrap_or_else(|| panic!("no var {name}"))
    };

    let bright = Prefab::from_path("/obj/lamp/bright");
    let rows = prefab_vars(env, &bright);
    // Built-in vars first.
    let name_at = rows.iter().position(|r| r.name == "name").unwrap();
    let brightness_at = rows.iter().position(|r| r.name == "brightness").unwrap();
    assert!(name_at < brightness_at);

    let brightness = row(&bright, "brightness");
    assert_eq!(brightness.value, "8");
    assert!(brightness.type_sets && !brightness.instance);
    let name = row(&bright, "name");
    assert_eq!(name.value, "\"lamp\"");
    assert!(!name.type_sets, "inherited from /obj/lamp");

    let mut instance = Prefab::from_path("/obj/lamp/bright");
    instance
        .vars
        .insert("name".to_owned(), Constant::string("desk lamp"));
    let name = row(&instance, "name");
    assert_eq!(name.value, "\"desk lamp\"");
    assert!(name.instance);

    // Globals (the root type's vars, BYOND's `NORTH` among them) are not a type's vars.
    assert!(
        !rows
            .iter()
            .any(|r| r.name == "global_lamps" || r.name == "NORTH")
    );
    // tmp, const and static vars are listed but marked, so the panel can hide them.
    for special in ["flicker", "MAX_BRIGHTNESS", "lamps"] {
        assert!(row(&bright, special).tmp_const_static, "{special}");
    }
    assert!(!brightness.tmp_const_static && !name.tmp_const_static);

    assert_eq!(
        row(&Prefab::from_path("/obj/lamp/computed"), "brightness").value,
        NOT_CONSTANT
    );

    // A type the codebase doesn't have shows only its own vars.
    let mut unknown = Prefab::from_path("/obj/gone");
    unknown.vars.insert("dir".to_owned(), Constant::Float(4.0));
    let rows = prefab_vars(env, &unknown);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].value, "4");
    assert!(rows[0].instance && !rows[0].type_sets);
}

#[test]
fn look_cache() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut looks = LookCache::new(env, 256);
    assert!(looks.is_empty());

    let lamp = looks.type_look(env, "/obj/lamp");
    // The icon file doesn't exist: the placeholder is drawn.
    let slot = lamp.slot.unwrap();
    assert_eq!(slot, looks.sprites().placeholder());
    assert_eq!(
        (slot.width, slot.height),
        (PLACEHOLDER_SIZE, PLACEHOLDER_SIZE)
    );
    assert_eq!(lamp.uv, slot.uv(256));
    assert_eq!(lamp.order.layer, 3.0);
    assert_eq!(lamp.order.kind, 2);

    // No icon: nothing to draw.
    assert_eq!(looks.type_look(env, "/obj/invisible").slot, None);

    // Each distinct prefab is worked out once.
    looks.type_look(env, "/obj/lamp");
    assert_eq!(looks.len(), 2);
    let mut moved = Prefab::from_path("/obj/lamp");
    moved
        .vars
        .insert("pixel_x".to_owned(), Constant::Float(6.0));
    let moved = looks.look(env, &moved);
    assert_eq!(moved.offset, [6, 0]);
    assert_eq!(looks.len(), 3);
}

#[test]
fn tile_defaults_come_from_world() {
    let load = |code: &str| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("test.dme"),
            "#include \"code.dm\"
",
        )
        .unwrap();
        std::fs::write(dir.path().join("code.dm"), code).unwrap();
        TileDefaults::from_env(&Environment::load(&dir.path().join("test.dme")).unwrap())
    };
    let set = load(
        "/turf/space
/area/space
/world
	turf = /turf/space
	area = /area/space
",
    );
    assert_eq!(set.turf, Prefab::from_path("/turf/space"));
    assert_eq!(set.area, Prefab::from_path("/area/space"));
    // DM's own defaults when the codebase doesn't set them.
    let unset = load(
        "/obj/thing
",
    );
    assert_eq!(unset.turf, Prefab::from_path("/turf"));
    assert_eq!(unset.area, Prefab::from_path("/area"));
}
