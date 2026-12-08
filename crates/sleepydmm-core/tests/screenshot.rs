//! Pictures of maps. The codebase's only icon is missing, so atoms draw the placeholder: a 32×32
//! checkerboard of magenta and black 8-pixel squares, magenta at the top left.

use sleepydmm_core::env::{DocComments, Environment};
use sleepydmm_core::map::{Constant, Coord3, GridMap, Prefab, Transaction};
use sleepydmm_core::screenshot::{Levels, Picture, ScreenshotError, Shot, render};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::view::{AtomFilter, LookCache, Visibility};

const CODE: &str = r#"
/obj/box
	icon = 'icons/missing.dmi'
/obj/box/noop
/obj/note
	name = "Note"
	desc = "Hello."
	var/text_pixel_size = 12
"#;

const MAGENTA: [u8; 4] = [255, 0, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const DARKENED: [u8; 4] = [166, 0, 166, 255];
const GAP: [u8; 4] = [48, 48, 48, 255];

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
    levels: Levels,
    multi_z: bool,
    half: bool,
    visibility: Visibility,
    tiles: Option<Selection>,
    blank: Vec<String>,
    comments: Option<DocComments>,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            z: 1,
            levels: Levels::Current,
            multi_z: false,
            half: false,
            visibility: Visibility::new(),
            tiles: None,
            blank: Vec::new(),
            comments: None,
        }
    }
}

fn picture(fixture: &Fixture, map: &GridMap, options: Options) -> Picture {
    let mut looks = LookCache::new(&fixture.env, 256);
    let shot = Shot {
        z: options.z,
        levels: options.levels,
        multi_z: options.multi_z,
        half: options.half,
        visibility: &options.visibility,
        atom_filter: &AtomFilter::Off,
        tiles: options.tiles.as_ref(),
        blank: &options.blank,
        comments: options.comments.as_ref(),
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
        levels: Levels::Current,
        multi_z: false,
        half: false,
        visibility: &Visibility::new(),
        atom_filter: &AtomFilter::Off,
        tiles: Some(&tiles),
        blank: &[],
        comments: None,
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

/// Three levels of `size`, level z with a box on tile (z, 1).
fn three_levels(size: (i32, i32)) -> GridMap {
    let atoms: Vec<_> = (1..=3)
        .map(|z| (Coord3::new(z, 1, z), boxed(&[])))
        .collect();
    map(Coord3::new(size.0, size.1, 3), &atoms)
}

#[test]
fn separate_levels_in_a_row_up_to_the_shown_one() {
    let fixture = fixture();
    // Square, so a row.
    let map = three_levels((3, 3));
    let options = Options {
        z: 2,
        levels: Levels::Separate,
        // Ignored.
        multi_z: true,
        ..Options::default()
    };
    let shot = picture(&fixture, &map, options);
    assert_eq!((shot.width, shot.height), (96 * 2 + 32, 96));
    assert_eq!(shot.pixel(0, 64), MAGENTA);
    assert_eq!(shot.pixel(96, 0), GAP);
    assert_eq!(shot.pixel(127, 95), GAP);
    // Level 2: only its own box.
    assert_eq!(shot.pixel(128, 64), BLACK);
    assert_eq!(shot.pixel(160, 64), MAGENTA);
}

#[test]
fn stacked_levels_show_those_below() {
    let fixture = fixture();
    let map = three_levels((3, 3));
    let options = Options {
        z: 3,
        levels: Levels::Stacked,
        ..Options::default()
    };
    let shot = picture(&fixture, &map, options);
    assert_eq!((shot.width, shot.height), (96 * 3 + 64, 96));
    assert_eq!(shot.pixel(0, 64), MAGENTA);
    assert_eq!(shot.pixel(32, 64), BLACK);
    assert_eq!(shot.pixel(128, 64), DARKENED);
    assert_eq!(shot.pixel(160, 64), MAGENTA);
    assert_eq!(shot.pixel(256, 64), DARKENED);
    assert_eq!(shot.pixel(288, 64), DARKENED);
    assert_eq!(shot.pixel(320, 64), MAGENTA);
}

#[test]
fn wide_levels_in_a_column_from_the_bottom() {
    let fixture = fixture();
    let map = three_levels((3, 2));
    let options = Options {
        z: 3,
        levels: Levels::Separate,
        ..Options::default()
    };
    let shot = picture(&fixture, &map, options);
    assert_eq!((shot.width, shot.height), (96, 64 * 3 + 64));
    // Level 3 at the top, level 1 at the bottom, each box on its lower row of tiles.
    assert_eq!(shot.pixel(64, 32), MAGENTA);
    assert_eq!(shot.pixel(0, 64), GAP);
    assert_eq!(shot.pixel(32, 128), MAGENTA);
    assert_eq!(shot.pixel(0, 224), MAGENTA);
}

#[test]
fn one_level_is_the_same_however_asked() {
    let fixture = fixture();
    let map = map(Coord3::new(3, 2, 1), &[(Coord3::new(1, 2, 1), boxed(&[]))]);
    let current = picture(&fixture, &map, Options::default());
    for levels in [Levels::Separate, Levels::Stacked] {
        let options = Options {
            levels,
            ..Options::default()
        };
        assert_eq!(picture(&fixture, &map, options), current);
    }
}

#[test]
fn selected_tiles_of_every_level() {
    let fixture = fixture();
    let atoms: Vec<_> = (1..=2)
        .flat_map(|z| (1..=2).map(move |y| (Coord3::new(2, y, z), boxed(&[]))))
        .collect();
    let map = map(Coord3::new(3, 3, 2), &atoms);
    // Two tiles over one another on level 2: taller than wide, so a row.
    let tiles = Selection::from_tiles([Coord3::new(2, 2, 2), Coord3::new(2, 3, 2)]);
    let options = Options {
        // The selection's level counts, not the shown one.
        z: 1,
        levels: Levels::Separate,
        tiles: Some(tiles),
        ..Options::default()
    };
    let shot = picture(&fixture, &map, options);
    assert_eq!((shot.width, shot.height), (32 * 2 + 32, 64));
    for left in [0, 64] {
        assert_eq!(shot.pixel(left, 0), BLACK);
        assert_eq!(shot.pixel(left, 32), MAGENTA);
    }
}

#[test]
fn blank_types_show_what_is_behind_them() {
    let fixture = fixture();
    let map = map(
        Coord3::new(1, 1, 2),
        &[
            (Coord3::new(1, 1, 1), boxed(&[])),
            (Coord3::new(1, 1, 2), Prefab::from_path("/obj/box/noop")),
        ],
    );
    let options = |multi_z, blank: &[&str]| Options {
        z: 2,
        multi_z,
        blank: blank.iter().map(|path| (*path).to_owned()).collect(),
        ..Options::default()
    };
    let drawn = picture(&fixture, &map, options(false, &[]));
    assert_eq!(drawn.pixel(0, 0), MAGENTA);
    let blank = picture(&fixture, &map, options(false, &["/obj/box/noop"]));
    assert!(blank.rgba.chunks_exact(4).all(|pixel| pixel == BLACK));
    let below = picture(&fixture, &map, options(true, &["/obj/box/noop"]));
    assert_eq!(below.pixel(0, 0), DARKENED);
    // Subtypes too.
    let all = picture(&fixture, &map, options(true, &["/obj"]));
    assert!(all.rgba.chunks_exact(4).all(|pixel| pixel == BLACK));
}

#[test]
fn half_resolution_is_the_picture_halved() {
    let fixture = fixture();
    // Taller than a band of drawing, with boxes either side of where bands meet.
    let atoms: Vec<_> = [1, 38, 39, 70]
        .into_iter()
        .flat_map(|y| (1..=2).map(move |z| (Coord3::new(1, y, z), boxed(&[]))))
        .collect();
    let map = map(Coord3::new(2, 70, 2), &atoms);
    // All but (1, 38).
    let tiles = Selection::from_tiles(
        (1..=70)
            .filter(|y| *y != 38)
            .map(|y| Coord3::new(1, y, 2))
            .chain([Coord3::new(2, 70, 2)]),
    );
    let options = |half| Options {
        z: 2,
        levels: Levels::Stacked,
        half,
        tiles: Some(tiles.clone()),
        ..Options::default()
    };
    let full = picture(&fixture, &map, options(false));
    assert_eq!((full.width, full.height), (64 * 2 + 32, 70 * 32));
    let rows = [
        (70, MAGENTA),
        (39, MAGENTA),
        (38, BLACK),
        (2, BLACK),
        (1, MAGENTA),
    ];
    for (y, color) in rows {
        assert_eq!(full.pixel(96, (70 - y) * 32), color, "row {y}");
    }
    assert_eq!(picture(&fixture, &map, options(true)), full.halved());
}

#[test]
fn too_big_counts_all_the_panels() {
    let fixture = fixture();
    // Each level fits; three of them don't.
    let map = map(Coord3::new(320, 320, 3), &[]);
    let mut looks = LookCache::new(&fixture.env, 256);
    let shot = Shot {
        z: 3,
        levels: Levels::Separate,
        multi_z: false,
        half: false,
        visibility: &Visibility::new(),
        atom_filter: &AtomFilter::Off,
        tiles: None,
        blank: &[],
        comments: None,
    };
    let result = render(&map, &shot, &fixture.env, &mut looks);
    assert!(matches!(result, Err(ScreenshotError::TooBig { .. })));
}

fn is_gold(pixel: &[u8]) -> bool {
    pixel[0] > 150 && pixel[1] > 100 && pixel[2] < 40
}

/// The panels (one level's width apart) with gold text in them.
fn gold_panels(picture: &Picture, panel_width: u32) -> Vec<u32> {
    let mut panels: Vec<u32> = (0..picture.height)
        .flat_map(|y| (0..picture.width).map(move |x| (x, y)))
        .filter(|&(x, y)| is_gold(&picture.pixel(x, y)))
        .map(|(x, _)| x / panel_width)
        .collect();
    panels.dedup();
    panels.sort_unstable();
    panels.dedup();
    panels
}

#[test]
fn comments_are_written_on_their_level() {
    let fixture = fixture();
    let config = DocComments {
        types: vec!["/obj/note".to_owned()],
        size_var: "text_pixel_size".to_owned(),
        // The top left of the tile.
        offset: [0, 32],
    };
    let note = || Prefab::from_path("/obj/note");
    let map = map(
        Coord3::new(3, 4, 2),
        &[
            (Coord3::new(1, 4, 1), note()),
            (Coord3::new(2, 4, 2), note()),
        ],
    );
    let with = |options: Options| Options {
        comments: Some(config.clone()),
        ..options
    };
    // Without the config, no comments.
    let plain = picture(&fixture, &map, Options::default());
    assert_eq!(gold_panels(&plain, 96), Vec::<u32>::new());
    let shown = picture(&fixture, &map, with(Options::default()));
    assert_eq!(gold_panels(&shown, 96), [0]);
    // The name starts in the tile's top left corner, inside the box's margin.
    let near_corner = (0..32).flat_map(|y| (0..64).map(move |x| (x, y)));
    assert!(
        near_corner
            .clone()
            .any(|(x, y)| is_gold(&shown.pixel(x, y)))
    );
    assert!(!(0..3).any(|y| is_gold(&shown.pixel(4, y))));

    // Each panel writes its own level's comments, below or not; lower levels' aren't repeated.
    let stacked = picture(
        &fixture,
        &map,
        with(Options {
            z: 2,
            levels: Levels::Stacked,
            ..Options::default()
        }),
    );
    // Two 96-pixel panels in a row, a 32-pixel gap between.
    assert_eq!(gold_panels(&stacked, 128), [0, 1]);
    let multi_z = picture(
        &fixture,
        &map,
        with(Options {
            z: 2,
            multi_z: true,
            ..Options::default()
        }),
    );
    // Level 2's note is a tile right of level 1's, whose comment would start left of it.
    assert_eq!(gold_panels(&multi_z, 32)[0], 1);

    // Hidden notes, and notes outside the selected tiles, aren't written.
    let mut visibility = Visibility::new();
    visibility.toggle("/obj/note");
    let hidden = picture(
        &fixture,
        &map,
        with(Options {
            visibility,
            ..Options::default()
        }),
    );
    assert_eq!(gold_panels(&hidden, 96), Vec::<u32>::new());
    let tiles = Selection::from_tiles([Coord3::new(3, 4, 1), Coord3::new(1, 1, 1)]);
    let elsewhere = picture(
        &fixture,
        &map,
        with(Options {
            tiles: Some(tiles),
            ..Options::default()
        }),
    );
    assert_eq!(gold_panels(&elsewhere, 96), Vec::<u32>::new());
}

#[test]
fn comment_sprites_are_left_out_below_the_pictured_level() {
    let fixture = fixture();
    // The boxes are the comments; their text is written far right, off the pictures.
    let config = DocComments {
        types: vec!["/obj/box".to_owned()],
        size_var: "text_pixel_size".to_owned(),
        offset: [1000, 32],
    };
    let map = three_levels((3, 3));
    let stacked = |comments: Option<DocComments>| {
        picture(
            &fixture,
            &map,
            Options {
                z: 3,
                levels: Levels::Stacked,
                comments,
                ..Options::default()
            },
        )
    };
    // Without the config, boxes are only boxes, darkened below.
    let plain = stacked(None);
    assert_eq!(plain.pixel(256, 64), DARKENED);
    let shot = stacked(Some(config.clone()));
    // Each panel draws its own level's comment sprite, and none from below.
    assert_eq!(shot.pixel(0, 64), MAGENTA);
    assert_eq!(shot.pixel(128, 64), BLACK);
    assert_eq!(shot.pixel(160, 64), MAGENTA);
    assert_eq!(shot.pixel(256, 64), BLACK);
    assert_eq!(shot.pixel(288, 64), BLACK);
    assert_eq!(shot.pixel(320, 64), MAGENTA);
    // The same in a multi-Z picture of the current level.
    let multi_z = picture(
        &fixture,
        &map,
        Options {
            z: 3,
            multi_z: true,
            comments: Some(config),
            ..Options::default()
        },
    );
    assert_eq!(multi_z.pixel(0, 64), BLACK);
    assert_eq!(multi_z.pixel(32, 64), BLACK);
    assert_eq!(multi_z.pixel(64, 64), MAGENTA);
}
