//! Finding the types a map uses that the codebase doesn't have, and getting rid of them.

use sleepydmm_core::Document;
use sleepydmm_core::env::Environment;
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::unknown_types::{
    UnknownType, UnknownTypeError, remove_unknown, replace_unknown, unknown_types,
};

const CODE: &str = r#"
/turf/space
/turf/floor
/area/space
/obj/lamp
/world
	turf = /turf/space
	area = /area/space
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

fn gone_lamp() -> Prefab {
    let mut lamp = Prefab::from_path("/obj/gone_lamp");
    lamp.vars.insert("name".to_owned(), Constant::string("old"));
    lamp
}

/// A 3×1 map: a lamp of a type that's gone on two tiles, an unknown turf on the third, and an
/// unknown area on the first.
fn doc() -> Document {
    let floor = || Prefab::from_path("/turf/floor");
    let area = || Prefab::from_path("/area/space");
    let mut map = GridMap::new(Coord3::new(3, 1, 1), vec![floor(), area()]);
    let mut tx = Transaction::new();
    tx.set_tile(
        Coord3::new(1, 1, 1),
        vec![gone_lamp(), floor(), Prefab::from_path("/area/gone")],
    );
    tx.set_tile(Coord3::new(2, 1, 1), vec![gone_lamp(), floor(), area()]);
    tx.set_tile(
        Coord3::new(3, 1, 1),
        vec![Prefab::from_path("/turf/gone"), area()],
    );
    map.apply(tx).unwrap();
    Document::new(map)
}

fn tile(doc: &Document, x: i32) -> Vec<Prefab> {
    doc.map()
        .grid()
        .get(Coord3::new(x, 1, 1))
        .unwrap()
        .prefabs
        .clone()
}

fn tiles(doc: &Document) -> Vec<Vec<Prefab>> {
    (1..=3).map(|x| tile(doc, x)).collect()
}

#[test]
fn unknown_types_are_listed_with_their_counts() {
    let fixture = fixture();
    let doc = doc();
    let found = unknown_types(doc.map(), &fixture.env);
    let expected =
        [("/area/gone", 1), ("/obj/gone_lamp", 2), ("/turf/gone", 1)].map(|(path, count)| {
            UnknownType {
                path: path.to_owned(),
                count,
            }
        });
    assert_eq!(found, expected);
}

#[test]
fn removing_an_unknown_type() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut doc = doc();
    let before = tiles(&doc);
    let tx = remove_unknown(doc.map(), env, "/obj/gone_lamp").unwrap();
    doc.apply("Remove", tx).unwrap();
    assert_eq!(
        tile(&doc, 2),
        [
            Prefab::from_path("/turf/floor"),
            Prefab::from_path("/area/space")
        ]
    );
    // A removed turf or area gets the default one.
    let tx = remove_unknown(doc.map(), env, "/turf/gone").unwrap();
    doc.apply("Remove", tx).unwrap();
    assert_eq!(tile(&doc, 3)[0], Prefab::from_path("/turf/space"));
    let tx = remove_unknown(doc.map(), env, "/area/gone").unwrap();
    doc.apply("Remove", tx).unwrap();
    assert_eq!(tile(&doc, 1)[1], Prefab::from_path("/area/space"));
    assert!(unknown_types(doc.map(), env).is_empty());
    for _ in 0..3 {
        doc.undo().unwrap();
    }
    assert_eq!(tiles(&doc), before);
}

#[test]
fn replacing_an_unknown_type() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut doc = doc();
    let before = tiles(&doc);
    let tx = replace_unknown(doc.map(), env, "/obj/gone_lamp", "/obj/lamp").unwrap();
    doc.apply("Replace", tx).unwrap();
    // Its vars stay.
    let mut lamp = gone_lamp();
    lamp.path = "/obj/lamp".to_owned();
    assert_eq!(tile(&doc, 1)[0], lamp);
    assert_eq!(tile(&doc, 2)[0], lamp);
    doc.undo().unwrap();
    assert_eq!(tiles(&doc), before);

    // Only by a type of the codebase, of the same kind.
    let result = replace_unknown(doc.map(), env, "/obj/gone_lamp", "/obj/also_gone");
    assert_eq!(
        result.unwrap_err(),
        UnknownTypeError::NotAType("/obj/also_gone".to_owned())
    );
    let result = replace_unknown(doc.map(), env, "/obj/gone_lamp", "/turf/floor");
    assert!(matches!(result, Err(UnknownTypeError::Bulk(_))));
}
