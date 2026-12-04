//! Pictures of maps. The codebase's only icon is missing, so atoms draw the placeholder: a 32×32
//! checkerboard of magenta and black 8-pixel squares, magenta at the top left.

use sleepydmm_core::env::Environment;
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::screenshot::{Picture, ScreenshotError, Shot, render};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::view::{AtomFilter, LookCache, Visibility};

const CODE: &str = r#"
/obj/box
	icon = 'icons/missing.dmi'
"#;

const MAGENTA: [u8; 4] = [255, 0, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

struct Fixture {
    dir: tempfile::TempDir,
    env: Environment,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("test.dme"), "#include \"code.dm\"\n").unwrap();
    std::fs::write(dir.path().join("code.dm"), CODE).unwrap();
    let env = Environment::load(&dir.path().join("test.dme")).unwrap();
    Fixture { dir, env }
}

fn boxed(vars: &[(&str, Constant)]) -> Prefab {
    let mut prefab = Prefab::from_path("/obj/box");
    for (name, value) in vars {
        prefab.vars.insert((*name).to_owned(), value.clone());
    }
    prefab
}

/// A map of `size` with nothing to draw but the atoms put on it.
fn map(size: Coord3, atoms: &[(Coord3, Prefab)]) -> GridMap {
    let empty = vec![Prefab::from_path("/turf"), Prefab::from_path("/area")];
    let mut map = GridMap::new(size, empty.clone());
    let mut tx = Transaction::new();
    for (coord, atom) in atoms {
        let mut prefabs = vec![atom.clone()];
        prefabs.extend(empty.clone());
        tx.set_tile(*coord, prefabs);
    }
    map.apply(tx).unwrap();
    map
}

struct Options {
    z: i32,
    multi_z: bool,
    visibility: Visibility,
    tiles: Option<Selection>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            z: 1,
            multi_z: false,
            visibility: Visibility::new(),
            tiles: None,
        }
    }
}

fn picture(fixture: &Fixture, map: &GridMap, options: Options) -> Picture {
    let mut looks = LookCache::new(&fixture.env, 256);
    let shot = Shot {
        z: options.z,
        multi_z: options.multi_z,
        visibility: &options.visibility,
        atom_filter: &AtomFilter::Off,
        tiles: options.tiles.as_ref(),
    };
    render(map, &shot, &fixture.env, &mut looks).unwrap()
}

#[test]
fn a_whole_level_on_black() {
    let fixture = fixture();
    let map = map(Coord3::new(3, 2, 1), &[(Coord3::new(1, 2, 1), boxed(&[]))]);
    let picture = picture(&fixture, &map, Options::default());
    assert_eq!((picture.width, picture.height), (96, 64));
    // Tile (1, 2) is at the top left.
    assert_eq!(picture.pixel(0, 0), MAGENTA);
    assert_eq!(picture.pixel(8, 0), BLACK);
    assert_eq!(picture.pixel(0, 32), BLACK);
    assert_eq!(picture.pixel(32, 0), BLACK);
    assert!(picture.rgba.chunks_exact(4).all(|pixel| pixel[3] == 255));
}

#[test]
fn tint_alpha_offsets_and_filters() {
    let fixture = fixture();
    let dim = boxed(&[
        ("color", Constant::string("#800000")),
        ("alpha", Constant::Float(128.0)),
    ]);
    let moved = boxed(&[
        ("pixel_x", Constant::Float(-4.0)),
        ("pixel_y", Constant::Float(8.0)),
    ]);
    let map = map(
        Coord3::new(3, 2, 1),
        &[(Coord3::new(1, 1, 1), dim), (Coord3::new(3, 1, 1), moved)],
    );
    let shown = picture(&fixture, &map, Options::default());
    assert_eq!(shown.pixel(0, 32), [64, 0, 0, 255]);
    // Up 8 and left 4: its top left is at (60, 24).
    assert_eq!(shown.pixel(60, 24), MAGENTA);
    assert_eq!(shown.pixel(59, 24), BLACK);

    let mut visibility = Visibility::new();
    visibility.toggle("/obj");
    let options = Options {
        visibility,
        ..Options::default()
    };
    let hidden = picture(&fixture, &map, options);
    assert!(hidden.rgba.chunks_exact(4).all(|pixel| pixel == BLACK));
}

#[test]
fn selected_tiles_only() {
    let fixture = fixture();
    let atoms: Vec<_> = (1..=4)
        .flat_map(|x| (1..=3).map(move |y| (Coord3::new(x, y, 1), boxed(&[]))))
        .collect();
    let map = map(Coord3::new(4, 3, 1), &atoms);
    // An L: (2, 1), (3, 1) and (2, 2).
    let tiles = Selection::from_tiles([
        Coord3::new(2, 1, 1),
        Coord3::new(3, 1, 1),
        Coord3::new(2, 2, 1),
    ]);
    let options = Options {
        tiles: Some(tiles),
        ..Options::default()
    };
    let picture = picture(&fixture, &map, options);
    assert_eq!((picture.width, picture.height), (64, 64));
    assert_eq!(picture.pixel(0, 0), MAGENTA);
    assert_eq!(picture.pixel(0, 32), MAGENTA);
    assert_eq!(picture.pixel(32, 32), MAGENTA);
    // The corner of the rectangle that isn't selected.
    for y in 0..32 {
        for x in 32..64 {
            assert_eq!(picture.pixel(x, y), BLACK);
        }
    }
}

#[test]
fn lower_levels_are_darkened() {
    let fixture = fixture();
    let map = map(
        Coord3::new(2, 1, 2),
        &[
            (Coord3::new(1, 1, 1), boxed(&[])),
            (Coord3::new(2, 1, 2), boxed(&[])),
        ],
    );
    let alone = Options {
        z: 2,
        ..Options::default()
    };
    assert_eq!(picture(&fixture, &map, alone).pixel(0, 0), BLACK);
    let below = Options {
        z: 2,
        multi_z: true,
        ..Options::default()
    };
    let below = picture(&fixture, &map, below);
    assert_eq!(below.pixel(0, 0), [166, 0, 166, 255]);
    assert_eq!(below.pixel(32, 0), MAGENTA);
}

#[test]
fn nothing_selected_is_an_error() {
    let fixture = fixture();
    let map = map(Coord3::new(2, 2, 1), &[]);
    let mut looks = LookCache::new(&fixture.env, 256);
    let tiles = Selection::new();
    let shot = Shot {
        z: 1,
        multi_z: false,
        visibility: &Visibility::new(),
        atom_filter: &AtomFilter::Off,
        tiles: Some(&tiles),
    };
    let result = render(&map, &shot, &fixture.env, &mut looks);
    assert!(matches!(result, Err(ScreenshotError::Empty)));
}

#[test]
fn halved_to_16_pixels_a_tile() {
    let fixture = fixture();
    let moved = boxed(&[("pixel_x", Constant::Float(1.0))]);
    let map = map(Coord3::new(2, 1, 1), &[(Coord3::new(1, 1, 1), moved)]);
    let half = picture(&fixture, &map, Options::default()).halved();
    assert_eq!((half.width, half.height), (32, 16));
    assert_eq!(half.rgba.len(), 32 * 16 * 4);
    // Half a black column and half a magenta one.
    assert_eq!(half.pixel(0, 0), [128, 0, 128, 255]);
    assert_eq!(half.pixel(1, 0), MAGENTA);
    assert_eq!(half.pixel(31, 15), BLACK);
}

#[test]
fn saved_as_png() {
    let fixture = fixture();
    let map = map(Coord3::new(1, 1, 1), &[(Coord3::new(1, 1, 1), boxed(&[]))]);
    let picture = picture(&fixture, &map, Options::default());
    let path = fixture.dir.path().join("shot.png");
    picture.save_png(&path).unwrap();
    let image = lodepng::decode32_file(&path).unwrap();
    assert_eq!((image.width, image.height), (32, 32));
    let saved: Vec<u8> = image
        .buffer
        .iter()
        .flat_map(|p| [p.r, p.g, p.b, p.a])
        .collect();
    assert_eq!(saved, picture.rgba);
}
