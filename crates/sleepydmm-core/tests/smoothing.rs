//! Smoothed walls: which neighbours a wall joins, and how it is drawn.

use std::path::Path;

use sleepydmm_core::env::{Environment, Layer, SmoothFlags, SmoothHints, Smoothing, WallMaterial};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::view::smoothing::{EAST, NORTH, NORTHEAST, SOUTH, SOUTHWEST, Smoother, WEST};
use sleepydmm_core::view::{Look, LookCache};

const CODE: &str = r##"
/turf/floor

/turf/wall
	icon = 'icons/preview.dmi'
	icon_state = "wall"
	var/smoothing_flags = 4
	var/smoothing_hints = 0
	var/list/canSmoothWith = list(/turf/wall, /obj/door)

/turf/wall/reinforced

/turf/wall/painted
	color = "#00ff00"

/turf/wall/exact
	smoothing_flags = 2
	canSmoothWith = list(/turf/wall/exact)

/turf/wall/exact/sub

/turf/wall/edge
	smoothing_flags = 20

/turf/wall/alone
	canSmoothWith = null

/turf/wall/flat
	smoothing_flags = 0

/turf/wall/no_corners
	icon = 'icons/masks.dmi'

/turf/other
	icon = 'icons/wall.dmi'
	var/smoothing_flags = 4

/atom/movable
	var/anchored = 0

/obj/door
	anchored = 1

/obj/door/loose
	anchored = 0

/material/steel
	var/wall_icon = 'icons/wall.dmi'
	var/wall_colour = "#808080"
	var/reinf_icon = "reinf"
	var/icon_colour = "#ff0000"
	var/multipart_reinf_icon = null

/material/bare

/material/steel/multipart
	multipart_reinf_icon = 'icons/wall.dmi'
"##;

/// The corner states, in the order frames are in `icons/wall.dmi`.
const CORNERS: [&str; 20] = [
    "1-i", "2-i", "3-i", "4-i", "1-n", "2-n", "3-s", "4-s", "1-w", "2-e", "3-w", "4-e", "1-nw",
    "2-ne", "3-sw", "4-se", "1-f", "2-f", "3-f", "4-f",
];

/// The colour a corner state fills its quarter with: its index in [`CORNERS`] in red.
fn corner_color(state: &str) -> [u8; 4] {
    let index = CORNERS.iter().position(|s| *s == state).unwrap();
    [10 * (index as u8 + 1), 0, 0, 255]
}

/// A one-row sheet of 32×32 frames, `frame(i, x, y)` giving each pixel.
fn write_dmi(path: &Path, states: &[&str], frame: impl Fn(usize, u32, u32) -> [u8; 4]) {
    let mut description = "# BEGIN DMI\nversion = 4.0\n\twidth = 32\n\theight = 32\n".to_owned();
    for state in states {
        description += &format!("state = \"{state}\"\n\tdirs = 1\n\tframes = 1\n");
    }
    description += "# END DMI\n";
    let width = 32 * states.len() as u32;
    let mut pixels = Vec::new();
    for y in 0..32 {
        for x in 0..width {
            pixels.extend(frame((x / 32) as usize, x % 32, y));
        }
    }
    let mut encoder = lodepng::Encoder::new();
    encoder
        .info_png_mut()
        .add_text("Description", &description)
        .unwrap();
    let bytes = encoder.encode(&pixels, width as usize, 32).unwrap();
    std::fs::write(path, bytes).unwrap();
}

struct Fixture {
    _dir: tempfile::TempDir,
    env: Environment,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("test.dme"), "#include \"code.dm\"\n").unwrap();
    std::fs::write(dir.path().join("code.dm"), CODE).unwrap();
    std::fs::create_dir(dir.path().join("icons")).unwrap();
    // Each corner state fills its own quarter: 1 top left, 2 top right, 3 bottom left, 4 bottom
    // right.
    write_dmi(&dir.path().join("icons/wall.dmi"), &CORNERS, |i, x, y| {
        let corner = CORNERS[i].as_bytes()[0] - b'0';
        let quarter = 1 + u8::from(x >= 16) + 2 * u8::from(y >= 16);
        if quarter == corner {
            corner_color(CORNERS[i])
        } else {
            [0; 4]
        }
    });
    write_dmi(
        &dir.path().join("icons/masks.dmi"),
        &["reinf"],
        |_, _, _| [255, 255, 255, 255],
    );
    let env = Environment::load(&dir.path().join("test.dme")).unwrap();
    Fixture { _dir: dir, env }
}

fn rules() -> Smoothing {
    let material = |types: &[&str], material: &str, reinforced: Option<&str>| WallMaterial {
        types: types.iter().map(|t| (*t).to_owned()).collect(),
        material: material.to_owned(),
        reinforced: reinforced.map(str::to_owned),
        smooth_with: None,
    };
    Smoothing {
        types: vec!["/turf/wall".to_owned()],
        flags: SmoothFlags {
            exact: 2,
            subtypes: 4,
            border: 16,
        },
        hints: SmoothHints {
            only_turfs: 2,
            cut_f: 1,
        },
        reinf_masks: "icons/masks.dmi".to_owned(),
        materials: vec![
            material(&["/turf/wall"], "/material/steel", None),
            material(
                &["/turf/wall/reinforced"],
                "/material/steel",
                Some("/material/steel"),
            ),
            material(&["/turf/wall/no_corners"], "/material/bare", None),
            WallMaterial {
                smooth_with: Some(vec!["/turf/wall/painted".to_owned()]),
                ..material(&["/turf/wall/painted"], "/material/steel", None)
            },
        ],
    }
}

/// A map of `size` of floors, with these atoms put on top (turfs replace the floor).
fn map(size: Coord3, atoms: &[(i32, i32, &str)]) -> GridMap {
    let floor = vec![Prefab::from_path("/turf/floor"), Prefab::from_path("/area")];
    let mut map = GridMap::new(size, floor.clone());
    let mut tx = Transaction::new();
    for &(x, y, path) in atoms {
        let prefabs = if path.starts_with("/turf") {
            vec![Prefab::from_path(path), Prefab::from_path("/area")]
        } else {
            vec![
                Prefab::from_path(path),
                Prefab::from_path("/turf/floor"),
                Prefab::from_path("/area"),
            ]
        };
        tx.set_tile(Coord3::new(x, y, 1), prefabs);
    }
    map.apply(tx).unwrap();
    map
}

fn mask(fixture: &Fixture, map: &GridMap, x: i32, y: i32) -> Option<u8> {
    let mut smoother = Smoother::new(Some(rules()));
    let mut looks = LookCache::new(&fixture.env, 256);
    let icons = looks.sprites_mut().icons();
    let coord = Coord3::new(x, y, 1);
    let tile = map.grid().get(coord).unwrap();
    smoother.mask_of(&fixture.env, icons, map, coord, &tile.prefabs[0].path)
}

#[test]
fn neighbours_it_smooths_with() {
    let fixture = fixture();
    let size = Coord3::new(5, 5, 1);
    // North, east and the corner between them; a diagonal alone doesn't count.
    let walls = map(
        size,
        &[
            (3, 3, "/turf/wall"),
            (3, 4, "/turf/wall"),
            (4, 3, "/turf/wall/reinforced"),
            (4, 4, "/turf/wall"),
            (2, 2, "/turf/wall"),
        ],
    );
    assert_eq!(mask(&fixture, &walls, 3, 3), Some(NORTH | EAST | NORTHEAST));
    // Anchored objs of canSmoothWith count; loose ones don't.
    let doors = map(
        size,
        &[
            (3, 3, "/turf/wall"),
            (3, 2, "/obj/door"),
            (2, 3, "/obj/door/loose"),
        ],
    );
    assert_eq!(mask(&fixture, &doors, 3, 3), Some(SOUTH));
    // An exact match leaves subtypes out.
    let exact = map(
        size,
        &[
            (3, 3, "/turf/wall/exact"),
            (3, 4, "/turf/wall/exact"),
            (3, 2, "/turf/wall/exact/sub"),
        ],
    );
    assert_eq!(mask(&fixture, &exact, 3, 3), Some(NORTH));
    // With the border flag, the map's edge counts.
    let edge = map(size, &[(1, 1, "/turf/wall/edge")]);
    assert_eq!(mask(&fixture, &edge, 1, 1), Some(SOUTH | WEST | SOUTHWEST));
    let corner = map(size, &[(1, 1, "/turf/wall")]);
    assert_eq!(mask(&fixture, &corner, 1, 1), Some(0));
    // Without canSmoothWith, it smooths with its own type.
    let alone = map(size, &[(3, 3, "/turf/wall/alone"), (3, 4, "/turf/wall")]);
    assert_eq!(mask(&fixture, &alone, 3, 3), Some(0));
    // The config's smooth_with replaces canSmoothWith.
    let painted = map(
        size,
        &[
            (3, 3, "/turf/wall/painted"),
            (3, 4, "/turf/wall"),
            (3, 2, "/turf/wall/painted"),
        ],
    );
    assert_eq!(mask(&fixture, &painted, 3, 3), Some(SOUTH));
}

#[test]
fn what_is_not_smoothed() {
    let fixture = fixture();
    let size = Coord3::new(3, 3, 1);
    for path in [
        "/turf/wall/flat",       // smoothing_flags is 0
        "/turf/wall/no_corners", // its icon (its material has none) has no corner states
        "/turf/other",           // not one of the config's types
    ] {
        let map = map(size, &[(2, 2, path)]);
        assert_eq!(mask(&fixture, &map, 2, 2), None, "{path}");
    }
    let map = map(size, &[(2, 2, "/turf/wall")]);
    let mut smoother = Smoother::new(None);
    let mut looks = LookCache::new(&fixture.env, 256);
    let icons = looks.sprites_mut().icons();
    let coord = Coord3::new(2, 2, 1);
    assert_eq!(
        smoother.mask_of(&fixture.env, icons, &map, coord, "/turf/wall"),
        None
    );
}

#[test]
fn reinforcement_is_drawn_under_the_corners() {
    let fixture = fixture();
    let walls = map(Coord3::new(3, 3, 1), &[(2, 2, "/turf/wall/reinforced")]);
    let mut smoother = Smoother::new(Some(rules()));
    let mut looks = LookCache::new(&fixture.env, 256);
    let coord = Coord3::new(2, 2, 1);
    let icons = looks.sprites_mut().icons();
    let prefab = Prefab::from_path("/turf/wall/reinforced");
    let (mask, smoothed) = smoother
        .smoothed(&fixture.env, icons, &walls, coord, &prefab)
        .unwrap();
    assert_eq!(mask, 0);
    let layer = |icon: &str, state: &str, color| Layer {
        icon: icon.to_owned(),
        icon_state: state.to_owned(),
        color,
    };
    assert_eq!(
        smoothed.layers,
        [
            layer("icons/masks.dmi", "reinf", [255, 0, 0]),
            layer("icons/wall.dmi", "1-i", [255; 3]),
            layer("icons/wall.dmi", "2-i", [255; 3]),
            layer("icons/wall.dmi", "3-i", [255; 3]),
            layer("icons/wall.dmi", "4-i", [255; 3]),
        ]
    );
    assert_eq!(smoothed.material_color, Some([128, 128, 128]));

    // A material with corners of its own for reinforcement gets those, smoothed the same.
    let mut config = rules();
    config.materials[1].reinforced = Some("/material/steel/multipart".to_owned());
    let mut smoother = Smoother::new(Some(config));
    let (_, smoothed) = smoother
        .smoothed(&fixture.env, icons, &walls, coord, &prefab)
        .unwrap();
    assert_eq!(smoothed.layers.len(), 8);
    assert_eq!(smoothed.layers[0], layer("icons/wall.dmi", "1-i", [255; 3]));
}

/// The colour of the pixel `(x, y)` of a look's sprite.
fn pixel(looks: &LookCache, look: &Look, x: u32, y: u32) -> [u8; 4] {
    let slot = look.slot.unwrap();
    let atlas = looks.sprites().atlas();
    let size = atlas.page_size() as usize;
    let pixels = atlas.pages()[slot.page].pixels();
    let at = ((slot.y + y) as usize * size + (slot.x + x) as usize) * 4;
    pixels[at..at + 4].try_into().unwrap()
}

#[test]
fn looks_are_smoothed_when_on() {
    let fixture = fixture();
    let env = &fixture.env;
    let walls = map(
        Coord3::new(4, 3, 1),
        &[
            (2, 2, "/turf/wall"),
            (3, 2, "/turf/wall"),
            (1, 1, "/turf/wall/painted"),
        ],
    );
    let wall = Prefab::from_path("/turf/wall");
    let at = Coord3::new(2, 2, 1);
    let mut looks = LookCache::new(env, 256);
    looks.set_smoothing(Some(rules()), false);
    let preview = looks.look(env, &wall);
    assert_eq!(looks.look_at(env, &walls, at, &wall), preview);

    let generation = looks.generation();
    looks.set_smooth(true);
    assert_ne!(looks.generation(), generation);
    let smoothed = looks.look_at(env, &walls, at, &wall);
    assert_ne!(smoothed.slot, preview.slot);
    assert_eq!(smoothed.order, preview.order);
    // Its material's colour, as it has none of its own.
    assert_eq!(smoothed.color, [128, 128, 128, 255]);
    // A neighbour to the east: the right-hand corners are "e", the left-hand ones alone.
    assert_eq!(pixel(&looks, &smoothed, 4, 4), corner_color("1-i"));
    assert_eq!(pixel(&looks, &smoothed, 20, 4), corner_color("2-e"));
    assert_eq!(pixel(&looks, &smoothed, 4, 20), corner_color("3-i"));
    assert_eq!(pixel(&looks, &smoothed, 20, 20), corner_color("4-e"));
    // The same prefab and neighbours give the same look.
    let east = looks.look_at(env, &walls, Coord3::new(3, 2, 1), &wall);
    assert_ne!(east.slot, smoothed.slot);
    assert_eq!(looks.look_at(env, &walls, at, &wall), smoothed);

    // An atom's own colour wins over its material's.
    let painted = Prefab::from_path("/turf/wall/painted");
    let look = looks.look_at(env, &walls, Coord3::new(1, 1, 1), &painted);
    assert_eq!(look.color, [0, 255, 0, 255]);
    let mut red = wall.clone();
    red.vars
        .insert("color".to_owned(), Constant::String("#ff0000".into()));
    assert_eq!(looks.look_at(env, &walls, at, &red).color, [255, 0, 0, 255]);

    // Off again: the preview icon.
    looks.set_smooth(false);
    assert_eq!(looks.look_at(env, &walls, at, &wall), preview);
}
