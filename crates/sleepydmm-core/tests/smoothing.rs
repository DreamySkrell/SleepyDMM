//! Drawing as in game: which neighbours walls, windows and tables join and how they are drawn,
//! window spawners, and painted doors.

use std::path::Path;

use sleepydmm_core::env::{
    DoorLayer, DoorPaint, Environment, Layer, PaintMarker, PixelOffsets, SmoothFlags, SmoothHints,
    Smoothing, SpawnedPart, Spawner, Tables, WallMaterial,
};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::view::door_paint::Painter;
use sleepydmm_core::view::smoothing::{
    EAST, NORTH, NORTHEAST, SOUTH, SOUTHWEST, Smoothed, Smoother, WEST,
};
use sleepydmm_core::view::{Look, LookCache};

const CODE: &str = r##"
/atom
	var/smoothing_flags = 0
	var/smoothing_hints = 0
	var/list/canSmoothWith = null
	var/list/can_blend_with = null
	var/blend_overlay = null
	var/attach_overlay = null

/turf/floor

/turf/wall
	icon = 'icons/preview.dmi'
	icon_state = "wall"
	smoothing_flags = 4
	canSmoothWith = list(/turf/wall, /obj/door, /obj/frame)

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
	smoothing_flags = 4

/atom/movable
	var/anchored = 0

/obj/door
	anchored = 1

/obj/door/loose
	anchored = 0

/obj/frame
	icon = 'icons/window.dmi'
	color = "#404040"
	layer = 2.7
	anchored = 1
	smoothing_flags = 4
	canSmoothWith = list(/turf/wall, /obj/frame)
	can_blend_with = list(/turf/wall)
	blend_overlay = "wall"

/obj/pane
	icon = 'icons/window.dmi'
	alpha = 128
	layer = 2.8
	anchored = 1
	smoothing_flags = 4
	canSmoothWith = list(/turf/wall, /obj/frame)
	can_blend_with = list(/turf/wall)
	blend_overlay = "wall"
	attach_overlay = "attach"

/obj/spawner
	icon = 'icons/spawner.dmi'
	layer = 5
	var/single = 1
	var/frame_path = /obj/frame
	var/pane_path = /obj/pane
	var/spawn_frame = 1
	var/frame_color = null

/obj/spawner/quarter
	single = 0

/obj/spawner/red
	frame_color = "#ff0000"

/obj/spawner/no_frame
	spawn_frame = 0

/obj/table
	icon = 'icons/preview.dmi'
	icon_state = "table"
	color = "#00ff00"
	anchored = 1
	var/flipped = 0
	var/carpeted = 0
	var/table_mat = null
	var/table_reinf = null

/obj/table/steel
	table_mat = /material/steel

/obj/table/steel/carpeted
	carpeted = 1

/obj/table/steel/flipped
	flipped = 1

/obj/table/rack
	flipped = -1
	table_mat = /material/steel

/obj/table/reinforced
	table_mat = /material/steel
	table_reinf = /material/steel

/obj/table/plastic
	table_mat = "Plastic"

/obj/window
	icon = 'icons/window.dmi'
	anchored = 1

/obj/window/east
	dir = 4

/obj/window/full
	dir = 5

/obj/airlock
	icon = 'icons/door.dmi'
	icon_state = "preview"
	density = 1
	var/door_color = "#808080"
	var/stripe_color = null
	var/glass = 0
	var/color_file = 'icons/door_color.dmi'
	var/stripe_file = 'icons/door_color.dmi'
	var/glass_file = 'icons/door_glass.dmi'

/obj/airlock/glass
	glass = 1

/obj/airlock/unpainted
	door_color = "none"

/obj/marker
	icon = 'icons/marker.dmi'
	var/fill_color = null
	var/stripe_color = null

/obj/marker/fill/red
	color = "#ff0000"

/obj/light
	icon = 'icons/window.dmi'
	pixel_x = 5

/obj/light/small

/obj/light/floor

/material
	var/name
	var/wall_icon
	var/wall_colour
	var/reinf_icon
	var/icon_colour
	var/multipart_reinf_icon
	var/icon_base = "solid"
	var/table_icon

/material/steel
	name = "steel"
	wall_icon = 'icons/wall.dmi'
	wall_colour = "#808080"
	reinf_icon = "reinf"
	icon_colour = "#ff0000"
	icon_base = "steel"
	table_icon = 'icons/steel_table.dmi'

/material/plastic
	name = "plastic"
	icon_colour = "#0000ff"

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
    write_dmi_dirs(path, states, 1, |state, _, x, y| frame(state, x, y));
}

/// A one-row sheet of states with `dirs` directions each (south, north, east, west),
/// `frame(state, dir_index, x, y)` giving each pixel.
fn write_dmi_dirs(
    path: &Path,
    states: &[&str],
    dirs: usize,
    frame: impl Fn(usize, usize, u32, u32) -> [u8; 4],
) {
    let mut description = "# BEGIN DMI\nversion = 4.0\n\twidth = 32\n\theight = 32\n".to_owned();
    for state in states {
        description += &format!("state = \"{state}\"\n\tdirs = {dirs}\n\tframes = 1\n");
    }
    description += "# END DMI\n";
    let width = 32 * (states.len() * dirs) as u32;
    let mut pixels = Vec::new();
    for y in 0..32 {
        for x in 0..width {
            let index = (x / 32) as usize;
            pixels.extend(frame(index / dirs, index % dirs, x % 32, y));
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
    write_dmi(&dir.path().join("icons/window.dmi"), &CORNERS, |_, _, _| {
        [0; 4]
    });
    let states = |prefixes: &[&str]| -> Vec<String> {
        prefixes
            .iter()
            .flat_map(|prefix| (0..8).map(move |corner| format!("{prefix}{corner}")))
            .collect()
    };
    let write_tables = |name: &str, states: Vec<String>| {
        let states: Vec<&str> = states.iter().map(String::as_str).collect();
        write_dmi_dirs(&dir.path().join(name), &states, 4, |_, _, _, _| WHITE);
    };
    write_tables("icons/table.dmi", states(&["", "solid_", "carpet_"]));
    write_tables("icons/steel_table.dmi", states(&["steel_", "reinf_steel_"]));
    write_tables("icons/table_reinf.dmi", states(&["reinf_"]));
    // A door's left half shows which direction's frame it is; its colour overlay fills the right.
    write_dmi_dirs(
        &dir.path().join("icons/door.dmi"),
        &["closed", "open", "preview"],
        4,
        |state, dir, x, _| {
            if x < 16 {
                [10 + 40 * dir as u8, 100 + state as u8, 0, 255]
            } else {
                [0; 4]
            }
        },
    );
    write_dmi_dirs(
        &dir.path().join("icons/door_color.dmi"),
        &["closed", "open"],
        4,
        |_, _, x, _| if x < 16 { [0; 4] } else { WHITE },
    );
    write_dmi_dirs(
        &dir.path().join("icons/door_glass.dmi"),
        &["closed", "open"],
        4,
        |_, _, _, _| [0; 4],
    );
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
        types: ["/turf/wall", "/obj/frame", "/obj/pane"]
            .map(str::to_owned)
            .to_vec(),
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
        spawners: vec![Spawner {
            types: vec!["/obj/spawner".to_owned()],
            when: "single".to_owned(),
            parts: vec![
                SpawnedPart {
                    path: "frame_path".to_owned(),
                    when: Some("spawn_frame".to_owned()),
                    color: vec!["frame_color".to_owned(), "color".to_owned()],
                },
                SpawnedPart {
                    path: "pane_path".to_owned(),
                    when: None,
                    color: Vec::new(),
                },
            ],
            quarter: Some("pane_path".to_owned()),
        }],
        tables: Some(Tables {
            types: vec!["/obj/table".to_owned()],
            icon: "icons/table.dmi".to_owned(),
            reinf_icon: "icons/table_reinf.dmi".to_owned(),
            material: "table_mat".to_owned(),
            reinforced: "table_reinf".to_owned(),
            materials: "/material".to_owned(),
            windows: vec!["/obj/window".to_owned(), "/obj/pane".to_owned()],
        }),
    }
}

fn door_paint() -> DoorPaint {
    let layer = |icon: &str, color: Option<&str>, when: &str| DoorLayer {
        icon: icon.to_owned(),
        color: color.map(str::to_owned),
        when: vec![when.to_owned()],
        unless: Vec::new(),
    };
    let marker = |types: &str, sets: &[(&str, &str)]| PaintMarker {
        types: vec![types.to_owned()],
        sets: sets
            .iter()
            .map(|&(door, marker)| (door.to_owned(), vec![marker.to_owned()]))
            .collect(),
    };
    DoorPaint {
        doors: vec!["/obj/airlock".to_owned()],
        closed_state: "closed".to_owned(),
        open_state: "open".to_owned(),
        none: Some("none".to_owned()),
        layers: vec![
            layer("color_file", Some("door_color"), "door_color"),
            layer("glass_file", None, "glass"),
            layer("stripe_file", Some("stripe_color"), "stripe_color"),
        ],
        markers: vec![
            marker(
                "/obj/marker",
                &[
                    ("door_color", "fill_color"),
                    ("stripe_color", "stripe_color"),
                ],
            ),
            marker("/obj/marker/fill", &[("door_color", "color")]),
        ],
    }
}

const WHITE: [u8; 4] = [255; 4];

fn layer(icon: &str, state: &str, color: [u8; 4]) -> Layer {
    Layer {
        color,
        ..Layer::new(icon, state)
    }
}

/// The frames of `icon`'s four quarter states `{prefix}{corner}`, in `color`.
fn quarters(icon: &str, prefix: &str, corners: [u8; 4], color: [u8; 4]) -> Vec<Layer> {
    corners
        .iter()
        .zip([1, 2, 4, 8])
        .map(|(corner, dir)| Layer {
            dir,
            ..layer(icon, &format!("{prefix}{corner}"), color)
        })
        .collect()
}

/// A map of `size` of floors, with these atoms put on each tile.
fn tiles(size: Coord3, atoms: &[(i32, i32, &[Prefab])]) -> GridMap {
    let floor = vec![Prefab::from_path("/turf/floor"), Prefab::from_path("/area")];
    let mut map = GridMap::new(size, floor.clone());
    let mut tx = Transaction::new();
    for &(x, y, prefabs) in atoms {
        let mut prefabs = prefabs.to_vec();
        prefabs.extend(floor.iter().cloned());
        tx.set_tile(Coord3::new(x, y, 1), prefabs);
    }
    map.apply(tx).unwrap();
    map
}

/// How the atom at (x, y) of `map` is drawn smoothed.
fn smoothed(fixture: &Fixture, map: &GridMap, x: i32, y: i32) -> Option<Smoothed> {
    let mut smoother = Smoother::new(Some(rules()));
    let mut looks = LookCache::new(&fixture.env, 256);
    let icons = looks.sprites_mut().icons();
    let coord = Coord3::new(x, y, 1);
    let prefab = &map.grid().get(coord).unwrap().prefabs[0];
    smoother.smoothed(&fixture.env, icons, map, coord, prefab)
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
    let smoothed = smoother
        .smoothed(&fixture.env, icons, &walls, coord, &prefab)
        .unwrap();
    assert_eq!(
        smoothed.layers,
        [
            layer("icons/masks.dmi", "reinf", [255, 0, 0, 255]),
            layer("icons/wall.dmi", "1-i", WHITE),
            layer("icons/wall.dmi", "2-i", WHITE),
            layer("icons/wall.dmi", "3-i", WHITE),
            layer("icons/wall.dmi", "4-i", WHITE),
        ]
    );
    assert_eq!(smoothed.material_color, Some([128, 128, 128]));

    // A material with corners of its own for reinforcement gets those, smoothed the same.
    let mut config = rules();
    config.materials[1].reinforced = Some("/material/steel/multipart".to_owned());
    let mut smoother = Smoother::new(Some(config));
    let smoothed = smoother
        .smoothed(&fixture.env, icons, &walls, coord, &prefab)
        .unwrap();
    assert_eq!(smoothed.layers.len(), 8);
    assert_eq!(smoothed.layers[0], layer("icons/wall.dmi", "1-i", WHITE));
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

#[test]
fn windows_blend_into_walls() {
    let fixture = fixture();
    // A pane between two walls: it joins them, and its corners and attach overlays meet them.
    let pane = map(
        Coord3::new(3, 3, 1),
        &[
            (1, 2, "/turf/wall"),
            (2, 2, "/obj/pane"),
            (3, 2, "/turf/wall"),
        ],
    );
    assert_eq!(mask(&fixture, &pane, 2, 2), Some(EAST | WEST));
    let window = |state| layer("icons/window.dmi", state, WHITE);
    assert_eq!(
        smoothed(&fixture, &pane, 2, 2).unwrap().layers,
        [
            window("4_attach"),
            window("8_attach"),
            window("1-w-wall"),
            window("2-e-wall"),
            window("3-w-wall"),
            window("4-e-wall"),
        ]
    );
    // A frame (no attach overlay) between a wall and another frame.
    let frames = map(
        Coord3::new(3, 3, 1),
        &[
            (1, 2, "/turf/wall"),
            (2, 2, "/obj/frame"),
            (3, 2, "/obj/frame"),
        ],
    );
    assert_eq!(
        smoothed(&fixture, &frames, 2, 2).unwrap().layers,
        [
            window("1-w-wall"),
            window("2-e"),
            window("3-w-wall"),
            window("4-e"),
        ]
    );
}

#[test]
fn spawners_are_drawn_as_what_they_spawn() {
    let fixture = fixture();
    let row = |spawner| {
        map(
            Coord3::new(4, 3, 1),
            &[(1, 2, "/turf/wall"), (2, 2, spawner), (3, 2, spawner)],
        )
    };
    let spawners = row("/obj/spawner");
    // Walls join the frame it spawns.
    assert_eq!(mask(&fixture, &spawners, 1, 2), Some(EAST));
    // Its frame under its pane, each smoothed and in its own colour; it is drawn where the pane
    // is.
    let frame = |state| layer("icons/window.dmi", state, [64, 64, 64, 255]);
    let pane = |state| layer("icons/window.dmi", state, [255, 255, 255, 128]);
    let drawn = smoothed(&fixture, &spawners, 2, 2).unwrap();
    assert_eq!(
        drawn.layers,
        [
            frame("1-w-wall"),
            frame("2-e"),
            frame("3-w-wall"),
            frame("4-e"),
            pane("8_attach"),
            pane("1-w-wall"),
            pane("2-e"),
            pane("3-w-wall"),
            pane("4-e"),
        ]
    );
    assert_eq!(drawn.spawner_order.as_deref(), Some("/obj/pane"));
    // The spawner's frame colour.
    let red = smoothed(&fixture, &row("/obj/spawner/red"), 2, 2).unwrap();
    assert_eq!(red.layers[0].color, [255, 0, 0, 255]);
    // Without a frame, walls don't join it (they don't join panes).
    let paned = row("/obj/spawner/no_frame");
    assert_eq!(mask(&fixture, &paned, 1, 2), Some(0));
    assert_eq!(smoothed(&fixture, &paned, 2, 2).unwrap().layers.len(), 5);
    // One that isn't drawn as what it spawns is drawn as itself, and nothing joins it.
    let quarter = row("/obj/spawner/quarter");
    assert_eq!(smoothed(&fixture, &quarter, 2, 2), None);
    assert_eq!(mask(&fixture, &quarter, 1, 2), Some(0));

    // Its look: the pane's draw order, colours in the sprite.
    let env = &fixture.env;
    let mut looks = LookCache::new(env, 256);
    looks.set_smoothing(Some(rules()), true);
    let spawner = Prefab::from_path("/obj/spawner");
    let look = looks.look_at(env, &spawners, Coord3::new(2, 2, 1), &spawner);
    assert_eq!(look.order, looks.type_look(env, "/obj/pane").order);
    assert_eq!(look.color, WHITE);
    assert_ne!(look.slot, looks.look(env, &spawner).slot);
}

#[test]
fn tables_join_tables_of_their_material() {
    let fixture = fixture();
    let p = Prefab::from_path;
    let map = tiles(
        Coord3::new(4, 4, 1),
        &[
            (1, 2, &[p("/obj/table/steel")]),
            (2, 2, &[p("/obj/table/steel")]),
            (3, 2, &[p("/obj/table/plastic")]),
            (2, 3, &[p("/obj/table/steel/flipped")]),
            (2, 1, &[p("/obj/table/rack")]),
        ],
    );
    // Joined to the west only: other materials, flipped tables and racks don't count.
    let steel = smoothed(&fixture, &map, 2, 2).unwrap();
    assert_eq!(
        steel.layers,
        quarters("icons/steel_table.dmi", "steel_", [1, 0, 0, 4], WHITE)
    );
    assert!(steel.plain);
    // A material without a table icon: the tables' icon in the material's colour. Named by its
    // name, in any case.
    assert_eq!(
        smoothed(&fixture, &map, 3, 2).unwrap().layers,
        quarters("icons/table.dmi", "solid_", [0; 4], [0, 0, 255, 255])
    );
    // Flipped tables and racks are drawn as they are.
    assert_eq!(smoothed(&fixture, &map, 2, 3), None);
    assert_eq!(smoothed(&fixture, &map, 2, 1), None);

    // A block of nine: the middle one is joined all round.
    let steel = [p("/obj/table/steel")];
    let block: Vec<(i32, i32, &[Prefab])> = (1..=3)
        .flat_map(|x| (1..=3).map(move |y| (x, y)))
        .map(|(x, y)| (x, y, &steel[..]))
        .collect();
    let block = tiles(Coord3::new(3, 3, 1), &block);
    assert_eq!(
        smoothed(&fixture, &block, 2, 2).unwrap().layers,
        quarters("icons/steel_table.dmi", "steel_", [7; 4], WHITE)
    );
}

#[test]
fn reinforcement_and_carpet_go_over_tables() {
    let fixture = fixture();
    let p = Prefab::from_path;
    let map = tiles(
        Coord3::new(3, 2, 1),
        &[
            (1, 1, &[p("/obj/table/reinforced")]),
            (3, 1, &[p("/obj/table/steel/carpeted")]),
            (2, 2, &[p("/obj/table")]),
        ],
    );
    // Its material's reinforced corners, then the reinforcing material's (generic, as the
    // reinforcement icon has none of steel's own).
    let mut expected = quarters("icons/steel_table.dmi", "reinf_steel_", [0; 4], WHITE);
    expected.extend(quarters("icons/table_reinf.dmi", "reinf_", [0; 4], WHITE));
    assert_eq!(smoothed(&fixture, &map, 1, 1).unwrap().layers, expected);
    let mut expected = quarters("icons/steel_table.dmi", "steel_", [0; 4], WHITE);
    expected.extend(quarters("icons/table.dmi", "carpet_", [0; 4], WHITE));
    assert_eq!(smoothed(&fixture, &map, 3, 1).unwrap().layers, expected);
    // A table without a material is a frame.
    assert_eq!(
        smoothed(&fixture, &map, 2, 2).unwrap().layers,
        quarters("icons/table.dmi", "", [0; 4], WHITE)
    );
}

#[test]
fn windows_keep_tables_apart() {
    let fixture = fixture();
    let p = Prefab::from_path;
    let table = p("/obj/table/steel");
    let corners = |map: &GridMap, x, y| {
        let layers = smoothed(&fixture, map, x, y).unwrap().layers;
        layers
            .iter()
            .map(|l| l.icon_state.clone())
            .collect::<Vec<_>>()
    };
    let alone = ["steel_0", "steel_0", "steel_0", "steel_0"];
    // A window between two tables, on the west one's tile, facing east.
    let windowed = tiles(
        Coord3::new(2, 1, 1),
        &[
            (1, 1, &[table.clone(), p("/obj/window/east")]),
            (2, 1, std::slice::from_ref(&table)),
        ],
    );
    assert_eq!(corners(&windowed, 1, 1), alone);
    assert_eq!(corners(&windowed, 2, 1), alone);
    // Facing south, it is beside them: they still join.
    let beside = tiles(
        Coord3::new(2, 1, 1),
        &[
            (1, 1, &[table.clone(), p("/obj/window")]),
            (2, 1, std::slice::from_ref(&table)),
        ],
    );
    assert_eq!(corners(&beside, 2, 1)[0], "steel_1");
    // A full window on its tile: joined to nothing.
    let full = tiles(
        Coord3::new(2, 1, 1),
        &[
            (1, 1, &[table.clone(), p("/obj/window/full")]),
            (2, 1, std::slice::from_ref(&table)),
        ],
    );
    assert_eq!(corners(&full, 1, 1), alone);
    // A quarter-window spawner puts windows on each side without another one: two in a row
    // under tables join each other, but not the table to the north.
    let spawner = p("/obj/spawner/quarter");
    let counter = tiles(
        Coord3::new(2, 2, 1),
        &[
            (1, 1, &[table.clone(), spawner.clone()]),
            (2, 1, &[table.clone(), spawner]),
            (1, 2, std::slice::from_ref(&table)),
        ],
    );
    assert_eq!(
        corners(&counter, 1, 1),
        ["steel_0", "steel_1", "steel_4", "steel_0"].map(String::from)
    );
    assert_eq!(corners(&counter, 1, 2), alone);
}

#[test]
fn table_looks_drop_their_preview_colour() {
    let fixture = fixture();
    let env = &fixture.env;
    let table = Prefab::from_path("/obj/table/steel");
    let map = tiles(
        Coord3::new(1, 1, 1),
        &[(1, 1, std::slice::from_ref(&table))],
    );
    let mut looks = LookCache::new(env, 256);
    looks.set_smoothing(Some(rules()), true);
    assert_eq!(looks.look(env, &table).color, [0, 255, 0, 255]);
    let look = looks.look_at(env, &map, Coord3::new(1, 1, 1), &table);
    assert_eq!(look.color, WHITE);
    assert_eq!(look.order, looks.look(env, &table).order);
}

/// How the door at (1, 1) of `map` is drawn painted.
fn painted(fixture: &Fixture, map: &GridMap) -> Option<Vec<Layer>> {
    let mut painter = Painter::new(Some(door_paint()));
    let mut looks = LookCache::new(&fixture.env, 256);
    let icons = looks.sprites_mut().icons();
    let coord = Coord3::new(1, 1, 1);
    let tile = map.grid().get(coord).unwrap();
    let door = tile.prefabs.iter().find(|p| p.path.starts_with("/obj/"))?;
    painter.painted(&fixture.env, icons, map, coord, door)
}

#[test]
fn doors_are_drawn_in_their_paint() {
    let fixture = fixture();
    let p = Prefab::from_path;
    let one = |prefabs: &[Prefab]| tiles(Coord3::new(1, 1, 1), &[(1, 1, prefabs)]);
    let door = |state| layer("icons/door.dmi", state, WHITE);
    let paint = |state, color| layer("icons/door_color.dmi", state, color);
    let grey = [128, 128, 128, 255];
    assert_eq!(
        painted(&fixture, &one(&[p("/obj/airlock")])).unwrap(),
        [door("closed"), paint("closed", grey)]
    );
    assert_eq!(
        painted(&fixture, &one(&[p("/obj/airlock/glass")])).unwrap(),
        [
            door("closed"),
            paint("closed", grey),
            layer("icons/door_glass.dmi", "closed", WHITE)
        ]
    );
    // "none" is no colour.
    assert_eq!(
        painted(&fixture, &one(&[p("/obj/airlock/unpainted")])).unwrap(),
        [door("closed")]
    );
    // Open, by its own vars.
    let mut open = p("/obj/airlock");
    open.vars.insert("density".to_owned(), Constant::Float(0.0));
    assert_eq!(
        painted(&fixture, &one(&[open])).unwrap(),
        [door("open"), paint("open", grey)]
    );
    // Markers on its tile paint it: a fill marker with its colour, a plain one with its vars.
    let red = [255, 0, 0, 255];
    let mut filled = vec![p("/obj/airlock"), p("/obj/marker/fill/red")];
    assert_eq!(
        painted(&fixture, &one(&filled)).unwrap(),
        [door("closed"), paint("closed", red)]
    );
    let mut stripe = p("/obj/marker");
    stripe.vars.insert(
        "stripe_color".to_owned(),
        Constant::String("#00ff00".into()),
    );
    filled.push(stripe);
    assert_eq!(
        painted(&fixture, &one(&filled)).unwrap(),
        [
            door("closed"),
            paint("closed", red),
            paint("closed", [0, 255, 0, 255])
        ]
    );
    // Other atoms aren't doors.
    assert_eq!(painted(&fixture, &one(&[p("/obj/marker")])), None);
}

#[test]
fn painted_door_looks_face_their_dir() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut door = Prefab::from_path("/obj/airlock");
    door.vars.insert("dir".to_owned(), Constant::Float(4.0));
    let marker = Prefab::from_path("/obj/marker/fill/red");
    let map = tiles(Coord3::new(1, 1, 1), &[(1, 1, &[door.clone(), marker])]);
    let at = Coord3::new(1, 1, 1);
    let mut looks = LookCache::new(env, 256);
    looks.set_smoothing(Some(rules()), true);
    // Without door paint rules, as it is.
    assert_eq!(looks.look_at(env, &map, at, &door), looks.look(env, &door));
    looks.set_door_paint(Some(door_paint()));
    let look = looks.look_at(env, &map, at, &door);
    // The east frame of "closed" (the first state), and the marker's red.
    assert_eq!(pixel(&looks, &look, 4, 4), [10 + 40 * 2, 100, 0, 255]);
    assert_eq!(pixel(&looks, &look, 20, 4), [255, 0, 0, 255]);
    looks.set_smooth(false);
    assert_eq!(looks.look_at(env, &map, at, &door), looks.look(env, &door));
}

#[test]
fn lights_are_offset_by_their_dir() {
    let fixture = fixture();
    let env = &fixture.env;
    let rule = |types: &str, offsets: &[(&str, [i32; 2])]| PixelOffsets {
        types: vec![types.to_owned()],
        offsets: offsets
            .iter()
            .map(|&(dir, offset)| (dir.to_owned(), offset))
            .collect(),
    };
    let mut looks = LookCache::new(env, 256);
    looks.set_smoothing(Some(rules()), true);
    looks.set_pixel_offsets(vec![
        rule("/obj/light", &[("north", [0, 22]), ("east", [12, 0])]),
        rule("/obj/light/small", &[("north", [0, 20])]),
        rule("/obj/light/floor", &[]),
    ]);
    let light = |path: &str, dir: f32| {
        let mut prefab = Prefab::from_path(path);
        prefab.vars.insert("dir".to_owned(), Constant::Float(dir));
        prefab
    };
    let map = tiles(Coord3::new(1, 1, 1), &[]);
    let at = Coord3::new(1, 1, 1);
    let mut offset = |prefab: &Prefab| looks.look_at(env, &map, at, prefab).offset;
    // By dir, replacing its own; the longest type path wins.
    assert_eq!(offset(&light("/obj/light", 1.0)), [0, 22]);
    assert_eq!(offset(&light("/obj/light", 4.0)), [12, 0]);
    assert_eq!(offset(&light("/obj/light/small", 1.0)), [0, 20]);
    // A dir the rule doesn't name, or a rule without offsets: its own.
    assert_eq!(offset(&light("/obj/light", 8.0)), [5, 0]);
    assert_eq!(offset(&light("/obj/light/floor", 1.0)), [5, 0]);
    // Only with smoothing on.
    looks.set_smooth(false);
    assert_eq!(
        looks
            .look_at(env, &map, at, &light("/obj/light", 1.0))
            .offset,
        [5, 0]
    );
}
