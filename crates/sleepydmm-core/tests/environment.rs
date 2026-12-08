//! Core features that need a loaded codebase: var rows, var editing and the look cache.

use sleepydmm_core::Document;
use sleepydmm_core::doc_comments::doc_comments;
use sleepydmm_core::env::{Access, AccessIds, DocComments, Environment, PLACEHOLDER_SIZE};
use sleepydmm_core::inspect::{NOT_CONSTANT, instance_vars, prefab_vars};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::map_size::new_map;
use sleepydmm_core::prefabs::{dir_variants, icon_state_variants};
use sleepydmm_core::rebase::candidates;
use sleepydmm_core::search::{
    AtomQuery, Query, TypeMatch, VarQuery, VarScope, VarTest, change_found, find,
};
use sleepydmm_core::tile_edit::TileDefaults;
use sleepydmm_core::tools::{AtomRef, Tool, ToolInput, ToolMods, ToolState};
use sleepydmm_core::var_edit::{
    VarChange, change_var, edit_instance, edit_prefab, parse_var_text, sanitize_document,
};
use sleepydmm_core::var_input::{LiveEdit, prefab_dir, turned};
use sleepydmm_core::view::{AtomFilter, LookCache, Point, Visibility};

const CODE: &str = r#"
/obj/lamp
	name = "lamp"
	icon = 'icons/missing.dmi'
	icon_state = "off"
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

/obj/corner/green/diagonal
/obj/corner/green/full
/obj/corner/blue/diagonal
/obj/corner/blue/full
/obj/corner/red/full
/obj/stripe/white/diagonal
/obj/stripe/white/full
/turf/tile/diagonal
/turf/tile/full

#define ACCESS_ENGINE 10

/obj/door
	var/list/req_access = null

/obj/door/engine
	req_access = list(ACCESS_ENGINE)

/obj/apc
	var/list/req_access = list(ACCESS_ENGINE)

/datum/access
	var/id = 0
	var/desc = ""
	var/abstract_type = null

/datum/access/station
	abstract_type = /datum/access/station

/datum/access/station/medical
	id = 5
	desc = "Medical"

/datum/access/station/paramedic
	id = 67
	desc = "Paramedic"

/datum/access/half
	id = 1.5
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
    // Only const and static are read-only.
    assert!(row(&bright, "MAX_BRIGHTNESS").read_only && row(&bright, "lamps").read_only);
    assert!(!row(&bright, "flicker").read_only && !brightness.read_only);

    // Each var knows the type that declares it, and the value resetting it gives.
    assert_eq!(brightness.declared_by.as_deref(), Some("/obj/lamp"));
    assert_eq!(name.declared_by.as_deref(), Some("/atom"));
    assert_eq!(brightness.default, "8");
    assert!(!brightness.modified);
    let mut dimmed = bright.clone();
    dimmed
        .vars
        .insert("brightness".to_owned(), Constant::Float(2.0));
    let dimmed_row = row(&dimmed, "brightness");
    assert_eq!(
        (dimmed_row.value.as_str(), dimmed_row.default.as_str()),
        ("2", "8")
    );
    assert!(dimmed_row.instance && dimmed_row.modified);
    // Set, but to the type's value: an instance var, not a change.
    let mut same = bright.clone();
    same.vars
        .insert("brightness".to_owned(), Constant::Float(8.0));
    assert!(row(&same, "brightness").instance && !row(&same, "brightness").modified);

    // Vars BYOND manages are left out, unless the instance sets one.
    assert!(!rows.iter().any(|r| r.name == "loc" || r.name == "type"));
    let mut placed = bright.clone();
    placed.vars.insert("x".to_owned(), Constant::Float(1.0));
    assert!(prefab_vars(env, &placed).iter().any(|r| r.name == "x"));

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
    assert!(rows[0].instance && !rows[0].type_sets && rows[0].modified);
    assert_eq!(rows[0].declared_by, None);
}

#[test]
fn instance_vars_are_the_set_ones_in_order() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut lamp = Prefab::from_path("/obj/lamp/bright");
    assert!(instance_vars(env, &lamp).is_empty());
    lamp.vars
        .insert("name".to_owned(), Constant::string("desk lamp"));
    lamp.vars
        .insert("brightness".to_owned(), Constant::Float(8.0));
    let rows = instance_vars(env, &lamp);
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["name", "brightness"]);
    // Rows as the variables panel has them.
    for row in rows {
        assert_eq!(
            Some(&row),
            prefab_vars(env, &lamp).iter().find(|r| r.name == row.name)
        );
    }
}

#[test]
fn access_datums_are_read_from_the_code() {
    let mut fixture = fixture();
    fixture
        .env
        .set_abstract_var(Some("abstract_type".to_owned()));
    let config = Access {
        vars: vec!["req_access".to_owned()],
        datum: "/datum/access".to_owned(),
        id_var: "id".to_owned(),
        desc_var: Some("desc".to_owned()),
    };
    let access = AccessIds::load(&fixture.env, &config);
    // Not the base, the abstract station type (id 0) or the one without a whole number id.
    let paths: Vec<&str> = access.all().iter().map(|d| d.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            "/datum/access/station/medical",
            "/datum/access/station/paramedic"
        ]
    );
    let paramedic = access.get(67).unwrap();
    assert_eq!(paramedic.desc, "Paramedic");
    assert_eq!(access.short_path(&paramedic.path), "…/station/paramedic");
    assert_eq!(access.short_path("/obj/other"), "/obj/other");
    assert!(access.get(0).is_none());
    assert!(access.is_access_var("req_access") && !access.is_access_var("name"));
    // A base the code lacks: no datums.
    let missing = Access {
        datum: "/datum/nothing".to_owned(),
        ..config
    };
    assert!(AccessIds::load(&fixture.env, &missing).all().is_empty());
}

fn lamp_with(name: &str, value: Constant) -> Prefab {
    let mut prefab = Prefab::from_path("/obj/lamp");
    prefab.vars.insert(name.to_owned(), value);
    prefab
}

#[test]
fn changing_vars() {
    let fixture = fixture();
    let env = &fixture.env;
    let lamp = Prefab::from_path("/obj/lamp");

    let dim = change_var(
        env,
        &lamp,
        "brightness",
        VarChange::Set(Constant::Float(2.0)),
    );
    assert_eq!(dim, lamp_with("brightness", Constant::Float(2.0)));
    // Setting the type's value removes the var, as does resetting it.
    let back = change_var(
        env,
        &dim,
        "brightness",
        VarChange::Set(Constant::Float(4.0)),
    );
    assert_eq!(back, lamp);
    assert_eq!(change_var(env, &dim, "brightness", VarChange::Reset), lamp);
    // `null` where the type has a value is a change.
    let unnamed = change_var(
        env,
        &lamp,
        "name",
        VarChange::Set(parse_var_text("").unwrap()),
    );
    assert_eq!(unnamed, lamp_with("name", Constant::Null(None)));
}

/// A 2×1 map with a lamp on each tile, plus a dimmed lamp on the first.
fn lamp_doc() -> Document {
    let base = [
        Prefab::from_path("/turf/floor"),
        Prefab::from_path("/area/hall"),
    ];
    let tile = |extra: &[Prefab]| -> Vec<Prefab> { extra.iter().chain(&base).cloned().collect() };
    let lamp = Prefab::from_path("/obj/lamp");
    let dim = lamp_with("brightness", Constant::Float(2.0));
    let mut map = GridMap::new(Coord3::new(2, 1, 1), tile(&[]));
    let mut tx = Transaction::new();
    tx.set_tile(Coord3::new(1, 1, 1), tile(&[dim, lamp.clone()]));
    tx.set_tile(Coord3::new(2, 1, 1), tile(&[lamp]));
    map.apply(tx).unwrap();
    Document::new(map)
}

#[test]
fn editing_an_instance() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut doc = lamp_doc();
    let before = doc.map().clone();
    let atom = AtomRef::at(doc.map(), Coord3::new(1, 1, 1), 1).unwrap();
    let red = change_var(
        env,
        &atom.prefab,
        "color",
        VarChange::Set(Constant::string("#f00")),
    );

    let (now, changes) = edit_instance(&mut doc, &atom, red.clone(), "Edit Variable")
        .unwrap()
        .unwrap();
    assert_eq!(now.prefab, red);
    assert!(now.is_current(doc.map()));
    assert_eq!(changes.tiles, vec![Coord3::new(1, 1, 1)]);
    // Only that atom: the other plain lamp is untouched.
    let other = &doc.map().grid().get(Coord3::new(2, 1, 1)).unwrap().prefabs[0];
    assert_eq!(*other, Prefab::from_path("/obj/lamp"));
    assert_eq!(doc.undo_name(), Some("Edit Variable"));

    // A stale atom changes nothing.
    assert_eq!(
        edit_instance(&mut doc, &atom, red, "Edit Variable").unwrap(),
        None
    );

    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn editing_a_prefab_replaces_every_copy() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut doc = lamp_doc();
    let before = doc.map().clone();
    let lamp = Prefab::from_path("/obj/lamp");
    let red = change_var(
        env,
        &lamp,
        "color",
        VarChange::Set(Constant::string("#f00")),
    );

    let changes = edit_prefab(&mut doc, &lamp, &red, "Replace Prefab").unwrap();
    assert_eq!(changes.tiles.len(), 2);
    let first = &doc.map().grid().get(Coord3::new(1, 1, 1)).unwrap().prefabs;
    // The dimmed lamp is another prefab and stays; order is kept.
    assert_eq!(first[0], lamp_with("brightness", Constant::Float(2.0)));
    assert_eq!(first[1], red);
    assert_eq!(
        doc.map().grid().get(Coord3::new(2, 1, 1)).unwrap().prefabs[0],
        red
    );
    assert_eq!(doc.undo_name(), Some("Replace Prefab"));

    // No copies left: nothing to do, and no undo step.
    assert!(
        edit_prefab(&mut doc, &lamp, &red, "Replace Prefab")
            .unwrap()
            .is_empty()
    );
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
    assert!(!doc.can_undo());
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

#[test]
fn generated_prefabs() {
    let fixture = fixture();
    let env = &fixture.env;
    let lamp = Prefab::from_path("/obj/lamp");
    let states = ["on".to_owned(), "off".to_owned(), "".to_owned()];

    // The type's own state ("off") is the lamp itself, so it is left out.
    assert_eq!(
        icon_state_variants(env, &lamp, &states),
        vec![
            lamp_with("icon_state", Constant::string("on")),
            lamp_with("icon_state", Constant::string("")),
        ]
    );
    // From the "on" lamp, "off" is the plain lamp.
    let on = lamp_with("icon_state", Constant::string("on"));
    assert_eq!(
        icon_state_variants(env, &on, &states),
        vec![lamp.clone(), lamp_with("icon_state", Constant::string(""))]
    );

    let dir = |d: f32| lamp_with("dir", Constant::Float(d));
    // Facing south, the default.
    assert_eq!(
        dir_variants(env, &lamp, 4),
        vec![dir(1.0), dir(4.0), dir(8.0)]
    );
    assert_eq!(dir_variants(env, &dir(1.0), 8).len(), 7);
    assert!(dir_variants(env, &dir(1.0), 8).contains(&lamp));
    assert!(dir_variants(env, &lamp, 1).is_empty());
}

#[test]
fn sanitizing_removes_vars_equal_to_the_type_value() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut redundant = lamp_with("brightness", Constant::Float(4.0));
    redundant
        .vars
        .insert("color".to_owned(), Constant::string("#f00"));
    redundant
        .vars
        .insert("name".to_owned(), Constant::string("lamp"));
    // Not constant on the type: can't tell, so it stays.
    let mut computed = Prefab::from_path("/obj/lamp/computed");
    computed
        .vars
        .insert("brightness".to_owned(), Constant::Float(1.0));
    // A type the codebase lacks: left alone.
    let mut unknown = Prefab::from_path("/obj/gone");
    unknown.vars.insert("dir".to_owned(), Constant::Float(2.0));

    let base = [
        Prefab::from_path("/turf/floor"),
        Prefab::from_path("/area/hall"),
    ];
    let mut map = GridMap::new(Coord3::new(2, 1, 1), base.to_vec());
    let mut tx = Transaction::new();
    let first: Vec<Prefab> = [redundant, computed.clone(), unknown.clone()]
        .into_iter()
        .chain(base.clone())
        .collect();
    tx.set_tile(Coord3::new(1, 1, 1), first);
    map.apply(tx).unwrap();
    let mut doc = Document::new(map);
    let before = doc.map().clone();

    let changes = sanitize_document(&mut doc, env).unwrap();
    assert_eq!(changes.tiles, vec![Coord3::new(1, 1, 1)]);
    let tile = &doc.map().grid().get(Coord3::new(1, 1, 1)).unwrap().prefabs;
    assert_eq!(tile[0], lamp_with("color", Constant::string("#f00")));
    assert_eq!((&tile[1], &tile[2]), (&computed, &unknown));
    assert_eq!(doc.undo_name(), Some("Sanitize Variables"));

    // Clean already: no step.
    assert!(sanitize_document(&mut doc, env).unwrap().is_empty());
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
    assert!(!doc.can_undo());
}

/// The use of a var search: one value, across unrelated types.
#[test]
fn search_by_var_value() {
    let fixture = fixture();
    let env = &fixture.env;
    let value = |text: &str| parse_var_text(text).unwrap();
    let with = |path: &str, text: &str| {
        let mut prefab = Prefab::from_path(path);
        prefab.vars.insert("req_access".to_owned(), value(text));
        prefab
    };
    let atoms = [
        Prefab::from_path("/obj/door"),
        Prefab::from_path("/obj/door/engine"),
        Prefab::from_path("/obj/apc"),
        with("/obj/apc", "list(5)"),
        with("/obj/door", "list(10)"),
        with("/obj/door/engine", "null"),
        Prefab::from_path("/obj/lamp"),
    ];
    let mut map = GridMap::new(
        Coord3::new(atoms.len() as i32, 1, 1),
        vec![Prefab::from_path("/turf")],
    );
    let mut tx = Transaction::new();
    for (x, atom) in (1..).zip(&atoms) {
        tx.set_tile(
            Coord3::new(x, 1, 1),
            vec![atom.clone(), Prefab::from_path("/turf")],
        );
    }
    map.apply(tx).unwrap();
    let found = |test: VarTest, scope: VarScope| -> Vec<i32> {
        let query = Query::Atoms(AtomQuery {
            path: String::new(),
            types: TypeMatch::Exact,
            var: Some(VarQuery {
                name: "req_access".to_owned(),
                test,
                scope,
            }),
        });
        find(&map, &query, Some(env), None)
            .iter()
            .map(|atom| atom.coord.x)
            .collect()
    };
    let engine = || VarTest::Is(value("list(10)"));
    assert_eq!(found(engine(), VarScope::Effective), [2, 3, 5]);
    assert_eq!(found(engine(), VarScope::OnMap), [5]);
    assert_eq!(found(VarTest::Any, VarScope::Effective), [1, 2, 3, 4, 5, 6]);
    assert_eq!(found(VarTest::Any, VarScope::OnMap), [4, 5, 6]);
    // A `null` on the map and a typed `null` in the code are the same value.
    let null = VarTest::Is(Constant::Null(None));
    assert_eq!(found(null, VarScope::Effective), [1, 6]);
    assert_eq!(
        found(VarTest::IsNot(value("list(10)")), VarScope::Effective),
        [1, 4, 6]
    );

    // "Search for This Var" looks for the value the atom has, wherever it comes from.
    let like = VarQuery::same_as(env, &atoms[1], "req_access");
    assert_eq!(like.test, engine());
    assert_eq!(like.scope, VarScope::Effective);
    let none = VarQuery::same_as(env, &atoms[6], "req_access");
    assert_eq!(none.test, VarTest::Any);
}

#[test]
fn var_edits_on_search_results() {
    let fixture = fixture();
    let env = &fixture.env;
    let value = |text: &str| parse_var_text(text).unwrap();
    let mut named = Prefab::from_path("/obj/door/engine");
    named
        .vars
        .insert("name".to_owned(), Constant::string("hatch"));
    let mut map = GridMap::new(Coord3::new(2, 1, 1), vec![Prefab::from_path("/turf")]);
    let mut tx = Transaction::new();
    tx.set_tile(
        Coord3::new(1, 1, 1),
        vec![
            Prefab::from_path("/obj/door"),
            Prefab::from_path("/obj/lamp"),
            Prefab::from_path("/turf"),
        ],
    );
    tx.set_tile(
        Coord3::new(2, 1, 1),
        vec![named, Prefab::from_path("/turf")],
    );
    map.apply(tx).unwrap();
    let before = map.clone();
    let everything = Query::Atoms(AtomQuery {
        path: "/obj".to_owned(),
        types: TypeMatch::SubtypesOnly,
        var: None,
    });
    let found = find(&map, &everything, Some(env), None);

    // The lamp has no access var; the engine door has this value already, from its type.
    let set = VarChange::Set(value("list(10)"));
    let edit = change_found(&map, &found, env, "req_access", &set);
    assert_eq!((edit.changed, edit.skipped), (1, 1));
    let undo = map.apply(edit.tx).unwrap().inverse;
    let tile = |map: &GridMap, x| {
        map.grid()
            .get(Coord3::new(x, 1, 1))
            .unwrap()
            .prefabs
            .clone()
    };
    assert_eq!(
        tile(&map, 1)[0].vars.get("req_access"),
        Some(&value("list(10)"))
    );
    assert!(tile(&map, 1)[1].vars.is_empty());
    assert_eq!(tile(&map, 2), tile(&before, 2));
    map.apply(undo).unwrap();
    assert_eq!(map.grid(), before.grid());

    // Reset removes the var where the map sets it.
    let edit = change_found(&map, &found, env, "name", &VarChange::Reset);
    assert_eq!((edit.changed, edit.skipped), (1, 0));
    let undo = map.apply(edit.tx).unwrap().inverse;
    assert!(tile(&map, 2)[0].vars.is_empty());
    map.apply(undo).unwrap();
    assert_eq!(map.grid(), before.grid());

    // Neither built-in nor const vars can be set.
    for name in ["loc", "MAX_BRIGHTNESS"] {
        let edit = change_found(&map, &found, env, name, &VarChange::Set(value("1")));
        assert_eq!((edit.changed, edit.skipped), (0, 3), "{name}");
        assert!(edit.tx.is_empty());
    }
}

#[test]
fn base_type_candidates() {
    let fixture = fixture();
    let env = &fixture.env;
    let green = "/obj/corner/green";
    let found = |types: &[&str]| candidates(env, green, types.iter().copied());

    // Every subpath must exist; siblings come first. Turfs don't stand in for objs.
    let all = found(&[
        green,
        "/obj/corner/green/diagonal",
        "/obj/corner/green/full",
    ]);
    assert_eq!(all.paths, ["/obj/corner/blue", "/obj/stripe/white"]);
    assert_eq!(all.siblings, 1);

    // Only what is there to replace has to exist.
    let full = found(&["/obj/corner/green/full"]);
    assert_eq!(
        full.paths,
        ["/obj/corner/blue", "/obj/corner/red", "/obj/stripe/white"]
    );
    assert_eq!(full.siblings, 2);

    // A type the codebase lacks has no stand-in.
    assert!(found(&["/obj/corner/green/gone"]).paths.is_empty());
    assert!(found(&[]).paths.is_empty());
}

/// A 3×1 map: lamps with brightness 5, 6 and 5.
fn lamps_doc() -> (Document, [Prefab; 2]) {
    let base = vec![
        Prefab::from_path("/turf/floor"),
        Prefab::from_path("/area/a"),
    ];
    let mut map = GridMap::new(Coord3::new(3, 1, 1), base.clone());
    let five = lamp_with("brightness", Constant::Float(5.0));
    let six = lamp_with("brightness", Constant::Float(6.0));
    let mut tx = Transaction::new();
    for (x, lamp) in [(1, &five), (2, &six), (3, &five)] {
        let mut prefabs = vec![lamp.clone()];
        prefabs.extend(base.clone());
        tx.set_tile(Coord3::new(x, 1, 1), prefabs);
    }
    map.apply(tx).unwrap();
    (Document::new(map), [five, six])
}

fn lamps(doc: &Document) -> Vec<Prefab> {
    doc.map()
        .grid()
        .tiles()
        .iter()
        .map(|tile| tile.prefabs[0].clone())
        .collect()
}

#[test]
fn a_live_edit_is_one_undo_step() {
    let fixture = fixture();
    let env = &fixture.env;
    let (mut doc, [five, six]) = lamps_doc();
    let before = doc.map().clone();

    let mut edit = LiveEdit::copies(Some(doc.map()), &five, "brightness");
    for value in [6.0, 4.0, 7.0] {
        let alive = edit.set(env, Some(&mut doc), "Drag", Constant::Float(value));
        assert!(alive.unwrap());
    }
    // Passing through 6 didn't pick up the lamp that was 6 already.
    let seven = lamp_with("brightness", Constant::Float(7.0));
    assert_eq!(lamps(&doc), [seven.clone(), six, seven.clone()]);
    assert_eq!(edit.prefab(), &seven);
    edit.finish(Some(&mut doc));
    assert!(!doc.is_editing());
    assert_eq!(doc.undo_name(), Some("Drag"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
    assert!(!doc.can_undo());
}

#[test]
fn a_live_edit_back_at_its_start_leaves_no_step() {
    let fixture = fixture();
    let env = &fixture.env;
    let (mut doc, [five, _]) = lamps_doc();
    let before = doc.map().clone();
    let atom = AtomRef::at(doc.map(), Coord3::new(1, 1, 1), 0).unwrap();

    let mut edit = LiveEdit::instance(&atom, "brightness");
    // Through the type's default, which removes the var.
    for value in [4.0, 5.0] {
        edit.set(env, Some(&mut doc), "Drag", Constant::Float(value))
            .unwrap();
    }
    assert_eq!(lamps(&doc)[0], five);
    assert!(!edit.is_changed());
    edit.finish(Some(&mut doc));
    assert_eq!(doc.map().grid(), before.grid());
    assert!(!doc.can_undo() && !doc.is_modified());
}

#[test]
fn a_live_edit_ends_when_something_else_commits() {
    let fixture = fixture();
    let env = &fixture.env;
    let (mut doc, [five, _]) = lamps_doc();
    let before = doc.map().clone();

    let mut edit = LiveEdit::copies(Some(doc.map()), &five, "brightness");
    edit.set(env, Some(&mut doc), "Drag", Constant::Float(7.0))
        .unwrap();
    doc.undo();
    let alive = edit.set(env, Some(&mut doc), "Drag", Constant::Float(8.0));
    assert!(!alive.unwrap());
    // Nor does finishing it touch another edit in progress.
    doc.begin("Other");
    edit.finish(Some(&mut doc));
    assert!(doc.is_editing());
    assert_eq!(doc.map().grid(), before.grid());
}

#[test]
fn a_live_edit_without_copies_only_changes_the_prefab() {
    let fixture = fixture();
    let env = &fixture.env;
    let (mut doc, _) = lamps_doc();
    let unused = lamp_with("brightness", Constant::Float(9.0));
    let mut edit = LiveEdit::copies(Some(doc.map()), &unused, "brightness");
    edit.set(env, Some(&mut doc), "Drag", Constant::Float(2.0))
        .unwrap();
    assert_eq!(
        edit.prefab(),
        &lamp_with("brightness", Constant::Float(2.0))
    );
    edit.finish(Some(&mut doc));
    assert!(!doc.can_undo());
}

#[test]
fn aiming_at_the_default_dir_removes_the_var() {
    let fixture = fixture();
    let map = GridMap::new(
        Coord3::new(1, 1, 1),
        vec![Prefab::from_path("/turf"), Prefab::from_path("/area")],
    );
    let mut doc = Document::new(map);
    let before = doc.map().clone();
    let mut lamp = Prefab::from_path("/obj/lamp");
    lamp.vars.insert("dir".to_owned(), Constant::Float(4.0));
    let defaults = TileDefaults::from_env(&fixture.env);
    let visibility = Visibility::new();
    // Below the tile's centre: south, which is every atom's own dir.
    let input = ToolInput {
        tile: Some(Coord3::new(1, 1, 1)),
        world: Some(Point::new(16.0, 30.0)),
        atom: None,
        prefab: Some(&lamp),
        mods: ToolMods::default(),
        aim: true,
        prefab_dirs: 4,
        ellipse: Default::default(),
        visibility: &visibility,
        defaults: &defaults,
        env: Some(&fixture.env),
    };
    let mut tools = ToolState::new(Tool::Add);
    tools.press(&mut doc, input).unwrap();
    tools.release(&mut doc, input).unwrap();
    let placed = &doc.map().grid().get(Coord3::new(1, 1, 1)).unwrap().prefabs[0];
    assert_eq!(placed, &Prefab::from_path("/obj/lamp"));
    doc.undo();
    assert_eq!(doc.map().grid(), before.grid());
}

const MARKED: &str = r#"
/datum
	var/abstract_type

/obj/base
	abstract_type = /obj/base

/obj/base/real

/obj/other/base
/obj/other/base/real

/obj/note
	name = "note"
	desc = "First.\n Second."
	var/text_pixel_size = 16

/turf/floor
/area/hall
"#;

fn marked() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("test.dme"), "#include \"code.dm\"\n").unwrap();
    std::fs::write(dir.path().join("code.dm"), MARKED).unwrap();
    let mut env = Environment::load(&dir.path().join("test.dme")).unwrap();
    env.set_abstract_var(Some("abstract_type".to_owned()));
    Fixture { _dir: dir, env }
}

#[test]
fn abstract_types_are_the_marked_ones_only() {
    let env = &marked().env;
    assert!(env.is_abstract("/obj/base"));
    // Subtypes inherit the var, but not its meaning.
    assert!(!env.is_abstract("/obj/base/real"));
    assert!(!env.is_abstract("/obj/note"));
    assert!(!env.is_abstract("/obj/missing"));
}

#[test]
fn abstract_types_are_not_placed() {
    let env = &marked().env;
    let defaults = TileDefaults::from_env(env);
    let visibility = Visibility::new();
    let coord = Coord3::new(1, 1, 1);
    for tool in [Tool::Add, Tool::Fill, Tool::Replace] {
        let mut doc = Document::new(new_map(Coord3::new(2, 2, 1), &defaults).unwrap());
        let tiles = |doc: &Document| {
            let grid = doc.map().grid();
            [1, 2].map(|x| grid.get(Coord3::new(x, 1, 1)).cloned())
        };
        let before = tiles(&doc);
        let atom = AtomRef::at(doc.map(), coord, 0).unwrap();
        let mut tools = ToolState::new(tool);
        let place = |path: &str, doc: &mut Document, tools: &mut ToolState| {
            let prefab = Prefab::from_path(path);
            let input = ToolInput {
                tile: Some(coord),
                world: None,
                atom: Some(&atom),
                prefab: Some(&prefab),
                mods: ToolMods::default(),
                aim: false,
                prefab_dirs: 1,
                ellipse: Default::default(),
                visibility: &visibility,
                defaults: &defaults,
                env: Some(env),
            };
            assert_eq!(
                tools.preview(&*doc, input).ghost_prefab.is_some(),
                path != "/obj/base"
            );
            tools.press(doc, input).unwrap();
            tools.release(doc, input).unwrap();
        };
        place("/obj/base", &mut doc, &mut tools);
        assert_eq!(tiles(&doc), before, "{tool:?}");
        assert!(doc.undo_name().is_none(), "{tool:?}");
        place("/obj/base/real", &mut doc, &mut tools);
        assert_ne!(tiles(&doc), before, "{tool:?}");
        doc.undo();
        assert_eq!(tiles(&doc), before, "{tool:?}");
    }
}

#[test]
fn abstract_types_are_no_new_base() {
    let env = &marked().env;
    let found = candidates(env, "/obj/other/base", ["/obj/other/base"]);
    assert!(!found.paths.iter().any(|path| path == "/obj/base"));
    assert!(found.paths.iter().any(|path| path == "/obj/note"));
}

#[test]
fn comments_are_read_off_the_map() {
    let env = &marked().env;
    let defaults = TileDefaults::from_env(env);
    let mut doc = Document::new(new_map(Coord3::new(2, 3, 1), &defaults).unwrap());
    let mut note = Prefab::from_path("/obj/note");
    note.vars
        .insert("text_pixel_size".to_owned(), Constant::Float(32.0));
    note.vars.insert("pixel_x".to_owned(), Constant::Float(3.0));
    let mut tx = Transaction::new();
    tx.set_tile(
        Coord3::new(2, 1, 1),
        vec![note, defaults.turf.clone(), defaults.area.clone()],
    );
    doc.apply("Add", tx).unwrap();
    let config = DocComments {
        types: vec!["/obj/note".to_owned()],
        size_var: "text_pixel_size".to_owned(),
        offset: [40, 90],
    };
    let find = |visibility: &Visibility| {
        doc_comments(doc.map(), 1, env, &config, visibility, &AtomFilter::Off)
    };
    let found = find(&Visibility::new());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].title, "note");
    assert_eq!(found[0].text, "First.\nSecond.");
    assert_eq!(found[0].size, 32.0);
    // The tile's bottom left is at (32, 96) in world pixels, which run downwards.
    assert_eq!(found[0].anchor, Point::new(32.0 + 43.0, 96.0 - 90.0));
    let mut hidden = Visibility::new();
    hidden.toggle("/obj");
    assert!(find(&hidden).is_empty());
}

#[test]
fn turning_a_prefab() {
    let fixture = fixture();
    let env = &fixture.env;
    let lamp = Prefab::from_path("/obj/lamp");
    // The type's dir: south, built in.
    assert_eq!(prefab_dir(env, &lamp), Some(2));
    let east = turned(env, &lamp, 4);
    assert_eq!(prefab_dir(env, &east), Some(4));
    assert_eq!(east.vars.get("dir"), Some(&Constant::Float(4.0)));
    // Back to the type's dir: the var goes.
    let south = turned(env, &east, 2);
    assert_eq!(south, lamp);
    let mut odd = lamp.clone();
    odd.vars.insert("dir".to_owned(), Constant::Float(1.5));
    assert_eq!(prefab_dir(env, &odd), None);
}
