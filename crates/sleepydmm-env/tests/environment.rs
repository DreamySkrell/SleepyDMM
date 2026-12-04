//! Environment, render vars and sprites, against a tiny codebase written to a temp folder.

use std::path::Path;

use sleepydmm_env::{
    Environment, IconCache, RenderVars, SpriteAtlas, SpriteError, SpriteSlot, VarValue,
};
use sleepydmm_map::{Constant, Prefab};

const CODE: &str = r##"
#define LAYER_HIGH 5

/world
	turf = /turf/floor
	area = /area/space

/area/space

/turf/floor
	icon = 'icons/test.dmi'
	icon_state = "floor"

/obj/pipe
	icon = 'icons/test.dmi'
	icon_state = "pipe"
	dir = 4
	layer = LAYER_HIGH
	pixel_x = 4
	pixel_w = 1
	pixel_y = -2
	color = "#ff0000"
	alpha = 128

/obj/pipe/north
	dir = 1

/obj/computed
	icon = 'icons/test.dmi'
	icon_state = pick("a", "b")

/obj/missing_state
	icon = 'icons/test.dmi'
	icon_state = "nope"

/obj/missing_icon
	icon = 'icons/nope.dmi'

/obj/no_icon

/obj/plain
	icon = 'icons/plain.png'

/obj/reparented
	parent_type = /obj/pipe
"##;

/// `test.dmi`'s states, in sheet order: "floor" (1 frame), "pipe" (4 dirs, 2 frames), "" (1).
const DMI_DESCRIPTION: &str = "# BEGIN DMI
version = 4.0
\twidth = 32
\theight = 32
state = \"floor\"
\tdirs = 1
\tframes = 1
state = \"pipe\"
\tdirs = 4
\tframes = 2
\tdelay = 1,1
state = \"\"
\tdirs = 1
\tframes = 1
# END DMI
";
const FRAMES: u32 = 10;
const COLUMNS: u32 = 4;

/// The colour every pixel of frame `i` has, so tests can tell frames apart.
fn frame_color(frame: u32) -> [u8; 4] {
    [frame as u8 * 20 + 10, 0, 0, 255]
}

/// An image of `columns` x `rows` 32x32 frames, frame `i` filled with `frame_color(i)`.
fn sheet(columns: u32, rows: u32) -> (Vec<u8>, u32, u32) {
    let (width, height) = (columns * 32, rows * 32);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            pixels.extend(frame_color((y / 32) * columns + x / 32));
        }
    }
    (pixels, width, height)
}

fn write_png(path: &Path, description: Option<&str>, columns: u32, rows: u32) {
    let (pixels, width, height) = sheet(columns, rows);
    let mut encoder = lodepng::Encoder::new();
    if let Some(description) = description {
        encoder
            .info_png_mut()
            .add_text("Description", description)
            .unwrap();
    }
    let bytes = encoder
        .encode(&pixels, width as usize, height as usize)
        .unwrap();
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
    let rows = FRAMES.div_ceil(COLUMNS);
    write_png(
        &dir.path().join("icons/test.dmi"),
        Some(DMI_DESCRIPTION),
        COLUMNS,
        rows,
    );
    write_png(&dir.path().join("icons/plain.png"), None, 1, 1);
    let env = Environment::load(&dir.path().join("test.dme")).unwrap();
    Fixture { _dir: dir, env }
}

fn with_var(path: &str, name: &str, value: Constant) -> Prefab {
    let mut prefab = Prefab::from_path(path);
    prefab.vars.insert(name.to_owned(), value);
    prefab
}

#[test]
fn type_tree() {
    let fixture = fixture();
    let env = &fixture.env;
    let obj = env.find("/obj").unwrap();
    let pipe = env.find("/obj/pipe").unwrap();
    let north = env.find("/obj/pipe/north").unwrap();
    assert_eq!(env.path(north), "/obj/pipe/north");
    assert_eq!(env.name(north), "north");
    assert_eq!(env.parent(north), Some(pipe));
    assert_eq!(env.parent(obj), Some(env.root()));
    assert_eq!(env.parent(env.root()), None);
    assert!(env.find("/obj/nothing").is_none());
    assert!(env.find("").is_none());

    let names: Vec<&str> = env.children(obj).iter().map(|&c| env.name(c)).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "children are sorted by name");
    assert!(names.contains(&"pipe") && names.contains(&"reparented"));
    assert_eq!(env.types().count(), env.stats().types);

    // `parent_type` decides inheritance, not the path.
    let reparented = env.find("/obj/reparented").unwrap();
    assert_eq!(env.parent(reparented), Some(obj));
    assert!(env.is_subtype(reparented, pipe));
    assert!(env.is_subtype(north, obj));
    assert!(!env.is_subtype(obj, pipe));
}

#[test]
fn var_lookup() {
    let fixture = fixture();
    let env = &fixture.env;
    let pipe = env.find("/obj/pipe").unwrap();
    let north = env.find("/obj/pipe/north").unwrap();
    let reparented = env.find("/obj/reparented").unwrap();

    assert_eq!(
        env.type_var(north, "dir"),
        VarValue::Value(&Constant::Float(1.0))
    );
    assert_eq!(
        env.type_var(north, "layer"),
        VarValue::Value(&Constant::Float(5.0))
    );
    assert_eq!(
        env.type_var(reparented, "icon_state"),
        VarValue::Value(&Constant::string("pipe"))
    );
    assert_eq!(env.type_var(pipe, "no_such_var"), VarValue::Missing);
    let computed = env.find("/obj/computed").unwrap();
    assert_eq!(env.type_var(computed, "icon_state"), VarValue::NotConstant);

    // Instance vars win, including an explicit null.
    let prefab = with_var("/obj/pipe", "dir", Constant::Float(8.0));
    assert_eq!(
        env.instance_var(&prefab, "dir"),
        VarValue::Value(&Constant::Float(8.0))
    );
    assert_eq!(
        env.instance_var(&prefab, "layer"),
        VarValue::Value(&Constant::Float(5.0))
    );
    let prefab = with_var("/obj/pipe", "icon_state", Constant::null().clone());
    assert_eq!(
        env.instance_var(&prefab, "icon_state").constant(),
        Some(Constant::null())
    );
    // Unknown types have only their own vars.
    let prefab = with_var("/obj/gone", "dir", Constant::Float(4.0));
    assert_eq!(
        env.instance_var(&prefab, "dir"),
        VarValue::Value(&Constant::Float(4.0))
    );
    assert_eq!(env.instance_var(&prefab, "layer"), VarValue::Missing);

    let names = env.var_names(north);
    assert!(names.contains(&"icon") && names.contains(&"dir") && names.contains(&"name"));
    assert_eq!(names.iter().filter(|&&n| n == "dir").count(), 1);

    assert_eq!(env.default_turf().as_deref(), Some("/turf/floor"));
    assert_eq!(env.default_area().as_deref(), Some("/area/space"));
}

#[test]
fn render_vars() {
    let fixture = fixture();
    let env = &fixture.env;
    let vars = env.render_vars(&Prefab::from_path("/obj/pipe"));
    assert_eq!(
        vars,
        RenderVars {
            icon: Some("icons/test.dmi".to_owned()),
            icon_state: "pipe".to_owned(),
            dir: 4,
            offset_x: 5,
            offset_y: -2,
            plane: 0,
            layer: 5.0,
            color: [255, 0, 0, 128],
            unknown_type: false,
            not_constant: Vec::new(),
        }
    );

    let vars = env.render_vars(&with_var("/obj/pipe", "pixel_y", Constant::Float(7.0)));
    assert_eq!(vars.offset_y, 7);

    // Built-in defaults: south, and the standard layers.
    let vars = env.render_vars(&Prefab::from_path("/obj/no_icon"));
    assert_eq!((vars.icon, vars.dir, vars.layer), (None, 2, 3.0));
    assert_eq!(vars.color, [255, 255, 255, 255]);
    assert_eq!(
        env.render_vars(&Prefab::from_path("/turf/floor")).layer,
        2.0
    );
    assert_eq!(
        env.render_vars(&Prefab::from_path("/area/space")).layer,
        1.0
    );

    let vars = env.render_vars(&Prefab::from_path("/obj/computed"));
    assert_eq!(vars.not_constant, vec!["icon_state"]);
    assert_eq!(vars.icon_state, "");

    let vars = env.render_vars(&Prefab::from_path("/obj/gone"));
    assert!(vars.unknown_type);
    assert_eq!(vars.icon, None);
}

#[test]
fn frame_selection() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut icons = IconCache::new(env.root_dir());
    let frame = |icons: &mut IconCache, state: &str, dir: i32| {
        icons.sprite("icons/test.dmi", state, dir).map(|s| s.frame)
    };
    assert_eq!(frame(&mut icons, "floor", 2), Ok(0));
    assert_eq!(
        frame(&mut icons, "floor", 4),
        Ok(0),
        "1-dir states ignore dir"
    );
    // "pipe" starts at frame 1: S, N, E, W.
    assert_eq!(frame(&mut icons, "pipe", 2), Ok(1));
    assert_eq!(frame(&mut icons, "pipe", 1), Ok(2));
    assert_eq!(frame(&mut icons, "pipe", 4), Ok(3));
    assert_eq!(frame(&mut icons, "pipe", 8), Ok(4));
    assert_eq!(
        frame(&mut icons, "pipe", 5),
        Ok(1),
        "diagonal on 4 dirs is south"
    );
    assert_eq!(frame(&mut icons, "pipe", 0), Ok(1), "no dir is south");
    // A missing state falls back to the "" state.
    assert_eq!(frame(&mut icons, "nope", 2), Ok(9));
    assert_eq!(
        icons.sprite("icons/nope.dmi", "", 2),
        Err(SpriteError::BadIcon)
    );
    assert_eq!(
        icons
            .sprite("icons/plain.png", "anything", 4)
            .map(|s| s.frame),
        Ok(0)
    );
    assert_eq!(icons.len(), 2, "each file is loaded once");

    assert_eq!(icons.state_dirs("icons/test.dmi", "pipe"), Some(4));
    assert_eq!(icons.state_dirs("icons/test.dmi", "floor"), Some(1));
    assert_eq!(
        icons.state_dirs("icons/test.dmi", "nope"),
        Some(1),
        "the \"\" state"
    );
    assert_eq!(icons.state_dirs("icons/plain.png", "x"), Some(1));
    assert_eq!(icons.state_dirs("icons/nope.dmi", ""), None);

    assert_eq!(
        icons.state_names("icons/test.dmi").unwrap(),
        ["floor", "pipe", ""]
    );
    assert_eq!(
        icons.state_names("icons/plain.png").unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(icons.state_names("icons/nope.dmi"), None);
}

#[test]
fn sprite_atlas() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut sprites = SpriteAtlas::new(env.root_dir(), 256);
    let mut slot = |path: &str| sprites.slot(&env.render_vars(&Prefab::from_path(path)));

    let SpriteSlot::Sprite(east) = slot("/obj/pipe") else {
        panic!("pipe has a sprite");
    };
    let SpriteSlot::Sprite(north) = slot("/obj/pipe/north") else {
        panic!("pipe has a sprite");
    };
    assert_ne!(east, north);
    assert_eq!(
        slot("/obj/reparented"),
        SpriteSlot::Sprite(east),
        "packed once"
    );
    assert_eq!(slot("/obj/no_icon"), SpriteSlot::None);
    assert!(matches!(
        slot("/obj/missing_icon"),
        SpriteSlot::Placeholder(_, SpriteError::BadIcon)
    ));
    assert!(matches!(slot("/obj/missing_state"), SpriteSlot::Sprite(_)));

    // The packed pixels are the frame's: east is frame 3, north frame 2.
    let page_size = sprites.atlas().page_size();
    let pixel = |sprites: &SpriteAtlas, x: u32, y: u32| {
        let start = ((y * page_size + x) * 4) as usize;
        sprites.atlas().pages()[0].pixels()[start..start + 4].to_vec()
    };
    assert_eq!(east.width, 32);
    assert_eq!(pixel(&sprites, east.x, east.y), frame_color(3));
    assert_eq!(pixel(&sprites, east.x + 31, east.y + 31), frame_color(3));
    assert_eq!(pixel(&sprites, north.x + 5, north.y + 9), frame_color(2));
    assert_eq!(sprites.take_dirty().len(), 1);
}

#[test]
fn check_report() {
    let fixture = fixture();
    let env = &fixture.env;
    let mut sprites = SpriteAtlas::new(env.root_dir(), 256);
    let prefabs: Vec<Prefab> = [
        "/obj/pipe",
        "/obj/pipe",
        "/obj/no_icon",
        "/obj/missing_icon",
        "/obj/computed",
        "/obj/gone",
    ]
    .into_iter()
    .map(Prefab::from_path)
    .collect();
    let report = sleepydmm_env::check_prefabs(env, &mut sprites, &prefabs);
    assert_eq!(report.prefabs, 5, "duplicates are checked once");
    // pipe, and computed (its icon_state reads as "", which the icon has).
    assert_eq!(report.drawn, 2);
    assert_eq!(report.no_icon, 2, "no_icon, and gone");
    assert_eq!(report.placeholders(), 1);
    assert!(report.bad_icons.contains_key("icons/nope.dmi"));
    assert!(report.unknown_types.contains("/obj/gone"));
    assert!(report.not_constant["icon_state"].contains("/obj/computed"));
}

#[test]
fn type_definition() {
    let fixture = fixture();
    let env = &fixture.env;
    let pipe = env.find("/obj/pipe").unwrap();
    let (file, line) = env.definition(pipe).unwrap();
    assert_eq!(file, fixture._dir.path().join("code.dm"));
    let expected = CODE.lines().position(|l| l == "/obj/pipe").unwrap() + 1;
    assert_eq!(line as usize, expected);
    // Built into BYOND and never declared in the code.
    assert_eq!(env.definition(env.find("/mob").unwrap()), None);
}
