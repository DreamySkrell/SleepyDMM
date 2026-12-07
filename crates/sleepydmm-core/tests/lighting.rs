//! Lighting: how lights fall off, what blocks them, areas, fixtures, and keeping up with edits.

use sleepydmm_core::Document;
use sleepydmm_core::env::{
    Environment, LightFixture, Lighting as Rules, NightMode, PixelOffsets, Starlight, VarIs,
};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::view::{ChunkId, Lighting};

const CODE: &str = r##"
/atom
	var/light_system = 1
	var/light_range = 0
	var/light_power = 1
	var/light_color = "#ffffff"

/turf
	var/use_starlight = 1

/turf/space

/turf/space/transit
	use_starlight = 0

/turf/simulated/floor

/area/exterior
	needs_starlight = 1

/area
	var/needs_starlight = 0
	var/static_lighting = 1
	var/base_lighting_alpha = 0
	var/base_lighting_color = "#ffffff"
	var/starts_with_nightmode = 0
	var/list/area_lighting = list("#ff0000", "#00ff00")

/area/space
	static_lighting = 0
	base_lighting_alpha = 255

/area/dim
	base_lighting_alpha = 51
	base_lighting_color = "#ff0000"

/area/unlit
	static_lighting = 0

/area/night
	starts_with_nightmode = 1

/turf/floor

/turf/wall
	opacity = 1

/obj/lamp
	light_range = 3
	light_power = 1

/obj/lamp/orange
	light_color = "#ff8000"

/obj/lamp/off
	light_range = 0

/obj/flashlight
	light_system = 2
	light_range = 3

/obj/door
	opacity = 1

/obj/light
	var/brightness_range = 4
	var/brightness_power = 1
	var/brightness_color = "#ffffff"
	var/status = 0
	var/randomize_color = 0
	var/supports_nightmode = 1
	var/nightmode = 0
	var/night_brightness_range = 2
	var/night_brightness_power = 0.5

/obj/light/broken
	status = 2

/obj/light/random
	randomize_color = 1

/obj/light/no_night
	supports_nightmode = 0
"##;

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

fn rules() -> Rules {
    Rules {
        plane: 100,
        opacity: "opacity".to_owned(),
        range: "light_range".to_owned(),
        power: "light_power".to_owned(),
        color: "light_color".to_owned(),
        system: VarIs {
            var: "light_system".to_owned(),
            value: 1,
        },
        area_static: "static_lighting".to_owned(),
        area_base_alpha: "base_lighting_alpha".to_owned(),
        area_base_color: "base_lighting_color".to_owned(),
        fixtures: vec![LightFixture {
            types: vec!["/obj/light".to_owned()],
            range: "brightness_range".to_owned(),
            power: "brightness_power".to_owned(),
            color: "brightness_color".to_owned(),
            on: Some(VarIs {
                var: "status".to_owned(),
                value: 0,
            }),
            random_color: Some("randomize_color".to_owned()),
            area_colors: Some("area_lighting".to_owned()),
            night: Some(NightMode {
                night_supported: "supports_nightmode".to_owned(),
                night: "nightmode".to_owned(),
                area_night: "starts_with_nightmode".to_owned(),
                night_range: "night_brightness_range".to_owned(),
                night_power: "night_brightness_power".to_owned(),
            }),
        }],
        starlight: Some(Starlight {
            range: 2.0,
            power: 0.5,
            color: "#ffffff".to_owned(),
            turf_var: "use_starlight".to_owned(),
            area_var: "needs_starlight".to_owned(),
            space: vec!["/turf/space".to_owned()],
            next_to: vec!["/turf/simulated".to_owned()],
        }),
    }
}

fn offsets() -> Vec<PixelOffsets> {
    vec![PixelOffsets {
        types: vec!["/obj/light".to_owned()],
        offsets: [("north".to_owned(), [0, 22])].into_iter().collect(),
    }]
}

/// A map of floors in `area`, with these atoms put on top (turfs replace the floor).
fn map(size: Coord3, area: &str, atoms: &[(i32, i32, Prefab)]) -> GridMap {
    let floor = vec![Prefab::from_path("/turf/floor"), Prefab::from_path(area)];
    let mut map = GridMap::new(size, floor.clone());
    let mut tx = Transaction::new();
    let mut tiles: std::collections::BTreeMap<(i32, i32), Vec<Prefab>> = Default::default();
    for (x, y, prefab) in atoms {
        let tile = tiles.entry((*x, *y)).or_insert_with(|| floor.clone());
        if prefab.path.starts_with("/turf") {
            let turf = tile.len() - 2;
            tile[turf] = prefab.clone();
        } else {
            tile.insert(0, prefab.clone());
        }
    }
    for ((x, y), prefabs) in tiles {
        tx.set_tile(Coord3::new(x, y, 1), prefabs);
    }
    map.apply(tx).unwrap();
    map
}

fn at(x: i32, y: i32, path: &str) -> (i32, i32, Prefab) {
    (x, y, Prefab::from_path(path))
}

fn with_var(mut prefab: Prefab, name: &str, value: f32) -> Prefab {
    prefab.vars.insert(name.to_owned(), Constant::Float(value));
    prefab
}

/// The lighting of z-level 1 of `map`, worked out.
fn lit(env: &Environment, map: &GridMap) -> Lighting {
    let doc = Document::new(map.clone());
    let mut lighting = Lighting::new(rules(), offsets());
    lighting.sync(env, &doc);
    lighting.prepare(env, doc.map(), 1);
    lighting
}

fn light(lighting: &Lighting, x: i32, y: i32) -> [f32; 3] {
    lighting.tile_light(Coord3::new(x, y, 1)).unwrap()
}

/// Every tile's light.
fn all_light(lighting: &Lighting, size: Coord3) -> Vec<[f32; 3]> {
    let mut out = Vec::new();
    for y in 1..=size.y {
        for x in 1..=size.x {
            out.push(light(lighting, x, y));
        }
    }
    out
}

#[test]
fn light_falls_off_with_distance() {
    let fixture = fixture();
    let size = Coord3::new(12, 12, 1);
    let map = map(size, "/area", &[at(5, 5, "/obj/lamp")]);
    let lighting = lit(&fixture.env, &map);
    // Each corner of its own tile is half a tile away each way: d = 1, so 1 - 1/4.
    assert_eq!(light(&lighting, 5, 5), [0.75; 3]);
    // Same distance any way round.
    assert_eq!(light(&lighting, 6, 5), light(&lighting, 4, 5));
    assert_eq!(light(&lighting, 5, 6), light(&lighting, 5, 4));
    assert!(light(&lighting, 6, 5)[0] < 0.75);
    assert!(light(&lighting, 7, 5)[0] < light(&lighting, 6, 5)[0]);
    // Out of range: dark.
    assert_eq!(light(&lighting, 9, 5), [0.0; 3]);
    assert_eq!(light(&lighting, 1, 12), [0.0; 3]);
    // Corners are rounded to 1/64: corner (7.5, 5.5) is d = 2.5 + 0.5 + 0.4 × 2 = 3.8 away.
    let corner = lighting
        .light_at(
            1,
            [8, 5],
            sleepydmm_core::view::Point::new(7.0 * 32.0, 7.0 * 32.0 - 0.0),
        )
        .unwrap();
    assert_eq!(corner[0], 3.0 / 64.0);
}

#[test]
fn coloured_light_and_lights_adding_up() {
    let fixture = fixture();
    let size = Coord3::new(12, 12, 1);
    let one = map(size, "/area", &[at(5, 5, "/obj/lamp/orange")]);
    let lighting = lit(&fixture.env, &one);
    let [r, g, b] = light(&lighting, 5, 5);
    assert_eq!(r, 0.75);
    assert_eq!(g, (0.75 * 128.0 / 255.0 * 64.0_f32).round() / 64.0);
    assert_eq!(b, 0.0);
    // Two lamps on a tile: 1.5 a channel, scaled down to 1.
    let two = map(
        size,
        "/area",
        &[at(5, 5, "/obj/lamp"), at(5, 5, "/obj/lamp")],
    );
    let lighting = lit(&fixture.env, &two);
    assert_eq!(light(&lighting, 5, 5), [1.0; 3]);
}

#[test]
fn opaque_tiles_cast_shadows() {
    let fixture = fixture();
    let size = Coord3::new(12, 12, 1);
    let open = map(size, "/area", &[at(3, 5, "/obj/lamp/orange")]);
    let mut lamp = with_var(Prefab::from_path("/obj/lamp"), "light_range", 5.0);
    lamp.vars
        .insert("light_power".to_owned(), Constant::Float(1.0));
    let mut atoms = vec![(3, 5, lamp.clone())];
    let unwalled = map(size, "/area", &atoms);
    let lighting = lit(&fixture.env, &unwalled);
    assert!(light(&lighting, 7, 5)[0] > 0.0);
    // A wall all along x = 5: nothing past it is lit, the wall's own far side neither.
    atoms.extend((1..=12).map(|y| at(5, y, "/turf/wall")));
    let walled = map(size, "/area", &atoms);
    let lighting = lit(&fixture.env, &walled);
    assert_eq!(light(&lighting, 7, 5), [0.0; 3]);
    assert_eq!(light(&lighting, 6, 5), [0.0; 3]);
    // The near side is as lit as before.
    let before = lit(&fixture.env, &unwalled);
    assert_eq!(light(&lighting, 4, 5), light(&before, 4, 5));
    // Opaque objs block too.
    let doors: Vec<_> = (1..=12).map(|y| at(5, y, "/obj/door")).collect();
    let lighting = lit(
        &fixture.env,
        &map(size, "/area", &[&atoms[..1], &doors].concat()),
    );
    assert_eq!(light(&lighting, 7, 5), [0.0; 3]);
    drop(open);
}

#[test]
fn areas_add_their_base_light_and_may_not_be_lit() {
    let fixture = fixture();
    let size = Coord3::new(8, 8, 1);
    let space = lit(&fixture.env, &map(size, "/area/space", &[]));
    assert_eq!(light(&space, 4, 4), [1.0; 3]);
    let dim = lit(&fixture.env, &map(size, "/area/dim", &[]));
    assert_eq!(light(&dim, 4, 4), [0.2, 0.0, 0.0]);
    // Lamps don't light areas without static lighting.
    let unlit = lit(
        &fixture.env,
        &map(size, "/area/unlit", &[at(4, 4, "/obj/lamp")]),
    );
    assert_eq!(light(&unlit, 4, 4), [0.0; 3]);
    // Base light adds to lamps', up to 1.
    let both = lit(
        &fixture.env,
        &map(size, "/area/dim", &[at(4, 4, "/obj/lamp")]),
    );
    assert_eq!(light(&both, 4, 4), [0.95, 0.75, 0.75]);
}

#[test]
fn only_static_lights_that_are_on() {
    let fixture = fixture();
    let size = Coord3::new(8, 8, 1);
    for path in ["/obj/lamp/off", "/obj/flashlight", "/obj/light/broken"] {
        let lighting = lit(&fixture.env, &map(size, "/area", &[at(4, 4, path)]));
        assert!(lighting.lights(1).is_empty(), "{path}");
        assert_eq!(light(&lighting, 4, 4), [0.0; 3], "{path}");
    }
    // A var set on the map counts.
    let lamp = with_var(Prefab::from_path("/obj/lamp/off"), "light_range", 2.0);
    let lighting = lit(&fixture.env, &map(size, "/area", &[(4, 4, lamp)]));
    assert_eq!(lighting.lights(1).len(), 1);
    // Small ranges are raised to 1.4.
    let lamp = with_var(Prefab::from_path("/obj/lamp"), "light_range", 0.5);
    let lighting = lit(&fixture.env, &map(size, "/area", &[(4, 4, lamp)]));
    assert_eq!(lighting.lights(1)[0].range, 1.4);
}

#[test]
fn fixtures_light_from_their_own_vars() {
    let fixture = fixture();
    let size = Coord3::new(10, 10, 1);
    let lighting = lit(&fixture.env, &map(size, "/area", &[at(5, 5, "/obj/light")]));
    let lights = lighting.lights(1);
    assert_eq!(lights.len(), 1);
    assert_eq!((lights[0].range, lights[0].power), (4.0, 1.0));
    // 1 - 1/5, to 1/64.
    assert_eq!(light(&lighting, 5, 5), [51.0 / 64.0; 3]);
    // Night mode, by its area or its own var; not if it doesn't support it.
    let night = lit(
        &fixture.env,
        &map(size, "/area/night", &[at(5, 5, "/obj/light")]),
    );
    assert_eq!(
        (night.lights(1)[0].range, night.lights(1)[0].power),
        (2.0, 0.5)
    );
    let own = with_var(Prefab::from_path("/obj/light"), "nightmode", 1.0);
    let own = lit(&fixture.env, &map(size, "/area", &[(5, 5, own)]));
    assert_eq!(own.lights(1)[0].range, 2.0);
    let no_night = lit(
        &fixture.env,
        &map(size, "/area/night", &[at(5, 5, "/obj/light/no_night")]),
    );
    assert_eq!(no_night.lights(1)[0].range, 4.0);
}

#[test]
fn fixtures_shine_from_the_wall_they_are_on() {
    let fixture = fixture();
    let size = Coord3::new(10, 10, 1);
    // Facing north, the config offsets it 22 pixels up: it shines from the tile above.
    let north = with_var(Prefab::from_path("/obj/light"), "dir", 1.0);
    let lighting = lit(&fixture.env, &map(size, "/area", &[(5, 5, north)]));
    assert_eq!(lighting.lights(1)[0].from, (5, 6));
    // Facing south, no rule: its own offset, under 16 pixels, keeps it on its tile.
    let south = with_var(Prefab::from_path("/obj/light"), "pixel_y", -10.0);
    let lighting = lit(&fixture.env, &map(size, "/area", &[(5, 5, south)]));
    assert_eq!(lighting.lights(1)[0].from, (5, 5));
    let lamp = with_var(Prefab::from_path("/obj/lamp"), "pixel_x", -20.0);
    let lighting = lit(&fixture.env, &map(size, "/area", &[(5, 5, lamp)]));
    assert_eq!(lighting.lights(1)[0].from, (4, 5));
    // It still sees from its own tile: a wall on the tile above doesn't hide the room.
    let north = with_var(Prefab::from_path("/obj/light"), "dir", 1.0);
    let walls: Vec<_> = (1..=10).map(|x| at(x, 6, "/turf/wall")).collect();
    let lighting = lit(
        &fixture.env,
        &map(size, "/area", &[vec![(5, 5, north)], walls].concat()),
    );
    assert!(light(&lighting, 5, 4)[0] > 0.0);
}

#[test]
fn random_fixture_colours_come_from_the_area_and_stay() {
    let fixture = fixture();
    let size = Coord3::new(10, 10, 1);
    let atoms: Vec<_> = (1..=10).map(|x| at(x, 5, "/obj/light/random")).collect();
    let map = map(size, "/area", &atoms);
    let colors = |lighting: &Lighting| {
        let mut lights = lighting.lights(1);
        lights.sort_by_key(|light| light.from);
        lights.iter().map(|light| light.color).collect::<Vec<_>>()
    };
    let first = colors(&lit(&fixture.env, &map));
    assert_eq!(first.len(), 10);
    assert!(
        first
            .iter()
            .all(|c| *c == [1.0, 0.0, 0.0] || *c == [0.0, 1.0, 0.0])
    );
    // Both colours show up among ten, and the same ones each time.
    assert!(first.contains(&[1.0, 0.0, 0.0]) && first.contains(&[0.0, 1.0, 0.0]));
    assert_eq!(colors(&lit(&fixture.env, &map)), first);
}

#[test]
fn edits_and_undo_keep_the_light_right() {
    let fixture = fixture();
    let env = &fixture.env;
    let size = Coord3::new(40, 40, 1);
    let start = map(
        size,
        "/area",
        &[at(5, 5, "/obj/lamp"), at(30, 30, "/obj/light")],
    );
    let mut doc = Document::new(start);
    let mut lighting = Lighting::new(rules(), offsets());
    lighting.sync(env, &doc);
    lighting.prepare(env, doc.map(), 1);
    let original = all_light(&lighting, size);
    let far = ChunkId { z: 1, cx: 2, cy: 2 };
    let far_version = lighting.version(far);

    let fresh = |doc: &Document| all_light(&lit(env, doc.map()), size);
    let edit = |doc: &mut Document, atoms: &[(i32, i32, &str)]| {
        let mut tx = Transaction::new();
        for &(x, y, path) in atoms {
            let mut prefabs = doc
                .map()
                .grid()
                .get(Coord3::new(x, y, 1))
                .unwrap()
                .prefabs
                .clone();
            if path.starts_with("/turf") {
                let turf = prefabs.len() - 2;
                prefabs[turf] = Prefab::from_path(path);
            } else {
                prefabs.insert(0, Prefab::from_path(path));
            }
            tx.set_tile(Coord3::new(x, y, 1), prefabs);
        }
        doc.apply("edit", tx).unwrap();
    };

    // A new lamp.
    edit(&mut doc, &[(8, 8, "/obj/lamp")]);
    lighting.sync(env, &doc);
    assert_eq!(all_light(&lighting, size), fresh(&doc));
    assert_eq!(lighting.version(far), far_version);
    assert_ne!(lighting.version(ChunkId { z: 1, cx: 0, cy: 0 }), 0);
    // A wall between the lamps and the tiles east of them.
    let wall: Vec<_> = (1..=12).map(|y| (10, y, "/turf/wall")).collect();
    edit(&mut doc, &wall);
    lighting.sync(env, &doc);
    assert_eq!(all_light(&lighting, size), fresh(&doc));
    // A door in it, next to the first lamp but not on its tile.
    edit(&mut doc, &[(6, 5, "/obj/door")]);
    lighting.sync(env, &doc);
    assert_eq!(all_light(&lighting, size), fresh(&doc));
    // The area of the fixture's tile, then its night mode.
    let mut tx = Transaction::new();
    let coord = Coord3::new(30, 30, 1);
    let mut prefabs = doc.map().grid().get(coord).unwrap().prefabs.clone();
    *prefabs.last_mut().unwrap() = Prefab::from_path("/area/night");
    tx.set_tile(coord, prefabs);
    doc.apply("area", tx).unwrap();
    lighting.sync(env, &doc);
    assert_eq!(all_light(&lighting, size), fresh(&doc));
    assert_eq!(
        light(&lighting, 30, 30),
        light(&lit(env, doc.map()), 30, 30)
    );
    // Undo it all: as it was, exactly.
    while doc.undo().is_some() {}
    lighting.sync(env, &doc);
    assert_eq!(all_light(&lighting, size), original);
}

#[test]
fn levels_are_worked_out_when_asked_for() {
    let fixture = fixture();
    let size = Coord3::new(8, 8, 2);
    let map = map(size, "/area", &[at(4, 4, "/obj/lamp")]);
    let doc = Document::new(map);
    let mut lighting = Lighting::new(rules(), offsets());
    lighting.sync(&fixture.env, &doc);
    assert_eq!(lighting.tile_light(Coord3::new(4, 4, 1)), None);
    assert_eq!(lighting.version(ChunkId { z: 1, cx: 0, cy: 0 }), 0);
    lighting.prepare(&fixture.env, doc.map(), 2);
    assert_eq!(lighting.tile_light(Coord3::new(4, 4, 1)), None);
    assert_eq!(lighting.tile_light(Coord3::new(4, 4, 2)), Some([0.0; 3]));
    lighting.prepare(&fixture.env, doc.map(), 1);
    assert_eq!(lighting.tile_light(Coord3::new(4, 4, 1)), Some([0.75; 3]));
    assert_eq!(lighting.plane(), 100);
}

#[test]
fn starlight_from_space_next_to_the_ship_and_starlit_areas() {
    let fixture = fixture();
    let env = &fixture.env;
    let size = Coord3::new(12, 12, 1);
    let space = |x, y| at(x, y, "/turf/space");
    let mut atoms: Vec<_> = (1..=12)
        .flat_map(|y| (1..=12).map(move |x| (x, y)))
        .map(|(x, y)| space(x, y))
        .collect();
    atoms.push(at(5, 5, "/turf/simulated/floor"));
    let start = map(size, "/area", &atoms);
    let lighting = lit(env, &start);
    // The eight space tiles around the floor.
    let mut from: Vec<_> = lighting.lights(1).iter().map(|light| light.from).collect();
    from.sort_unstable();
    assert_eq!(from.len(), 8);
    assert!(
        from.iter()
            .all(|&(x, y)| (x - 5).abs() <= 1 && (y - 5).abs() <= 1)
    );
    assert!(light(&lighting, 5, 5)[0] > 0.0);
    assert_eq!(light(&lighting, 10, 10), [0.0; 3]);
    // Space that doesn't take starlight.
    let mut transit = atoms.clone();
    transit.extend((4..=6).flat_map(|y| (4..=6).map(move |x| at(x, y, "/turf/space/transit"))));
    transit.push(at(5, 5, "/turf/simulated/floor"));
    assert!(lit(env, &map(size, "/area", &transit)).lights(1).is_empty());
    // Starlit areas light every turf in them.
    let exterior = lit(env, &map(Coord3::new(4, 4, 1), "/area/exterior", &[]));
    assert_eq!(exterior.lights(1).len(), 16);

    // A floor put down elsewhere lights the space around it; taking it away, no more.
    let mut doc = Document::new(start);
    let mut lighting = Lighting::new(rules(), offsets());
    lighting.sync(env, &doc);
    lighting.prepare(env, doc.map(), 1);
    let before = all_light(&lighting, size);
    let mut tx = Transaction::new();
    let coord = Coord3::new(10, 10, 1);
    let mut prefabs = doc.map().grid().get(coord).unwrap().prefabs.clone();
    prefabs[0] = Prefab::from_path("/turf/simulated/floor");
    tx.set_tile(coord, prefabs);
    doc.apply("floor", tx).unwrap();
    lighting.sync(env, &doc);
    assert_eq!(lighting.lights(1).len(), 16);
    assert_eq!(
        all_light(&lighting, size),
        all_light(&lit(env, doc.map()), size)
    );
    doc.undo().unwrap();
    lighting.sync(env, &doc);
    assert_eq!(all_light(&lighting, size), before);
}
