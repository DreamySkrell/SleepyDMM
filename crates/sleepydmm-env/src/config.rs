//! Codebase config: the rules that differ between SS13 codebases (`configs/*.toml`).
//!
//! The configs in the repository's `configs/` folder are built into the program, and the one
//! whose `dme` matches the loaded environment's `.dme` file name is used. A config file can also
//! be given explicitly, e.g. to try changes without rebuilding.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

use crate::EnvError;

/// The config format version this build reads.
pub const CONFIG_VERSION: u32 = 1;

/// Configs built into the program: (file name, contents).
const BUILTIN: &[(&str, &str)] = &[("aurora.toml", include_str!("../../../configs/aurora.toml"))];

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodebaseConfig {
    /// Format version; must be [`CONFIG_VERSION`].
    pub version: u32,
    /// Display name of the codebase.
    pub name: String,
    /// File name of the codebase's `.dme`, e.g. `aurorastation.dme`. Matched without case.
    pub dme: String,
    /// Visibility presets for the environment panel, shown after Area, Turf, Obj and Mob.
    #[serde(default)]
    pub filters: Vec<FilterPreset>,
    /// The var in which an abstract type holds its own path (Aurora's `ABSTRACT_TYPE`). Such
    /// types can't be placed.
    #[serde(default)]
    pub abstract_var: Option<String>,
    /// Atoms whose `name` and `desc` are written on the map; without it, none are.
    #[serde(default)]
    pub doc_comments: Option<DocComments>,
    /// What bounds a room for the tile menu's Select Room.
    #[serde(default)]
    pub select_room: SelectRoom,
    /// How screenshots differ from the map view.
    #[serde(default)]
    pub screenshot: Screenshot,
    /// How Autopipe works; without it, there is no Autopipe.
    #[serde(default)]
    pub autopipe: Option<Autopipe>,
    /// How Autowire works; without it, there is no Autowire.
    #[serde(default)]
    pub autowire: Option<Autowire>,
    /// What Autodecals paints with; without it, there is no Autodecals.
    #[serde(default)]
    pub autodecals: Option<AutoDecals>,
    /// Which atoms are drawn smoothed, as the game smooths them; without it, none are.
    #[serde(default)]
    pub smoothing: Option<Smoothing>,
    /// Which doors are drawn in the colours they are painted, as the game draws them; without
    /// it, they are drawn as they are.
    #[serde(default)]
    pub door_paint: Option<DoorPaint>,
    /// Pixel offsets types get by their `dir` in `Initialize()`, as Aurora's
    /// `set_pixel_offsets()` sets them; drawn with smoothing on.
    #[serde(default)]
    pub pixel_offsets: Vec<PixelOffsets>,
    /// Vars holding access ids, shown as the access datums the ids belong to; without it, they
    /// are plain values.
    #[serde(default)]
    pub access: Option<Access>,
    /// How light falls on the map, for View > Lighting; without it, there is no lighting.
    #[serde(default)]
    pub lighting: Option<Lighting>,
    /// How atoms turn and flip with what they are on (rotating or mirroring a selection or a
    /// map), beyond their `dir`, pixel offsets and types named by a dir.
    #[serde(default)]
    pub orient: Orient,
}

/// What turning and flipping atoms needs to know that the code doesn't say plainly. Without any
/// of it, an atom's `dir` and pixel offsets turn, and a type named by a dir (`apc/north`) becomes
/// its sibling named by the new dir.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Orient {
    /// Types (with subtypes) whose `icon_state` is `"d1-d2"`, the dirs of their two ends (0 the
    /// middle of the tile), as cables: the ends turn, and the type becomes the one with the new
    /// `icon_state` in the same family if the atom took its own from its type.
    #[serde(default)]
    pub cables: Vec<String>,
    /// Pairs of types that are each other's mirror image, with their subtypes (`tvalve/digital`
    /// and `tvalve/mirrored/digital`); a mirror swaps them.
    #[serde(default)]
    pub mirror_pairs: Vec<[String; 2]>,
    /// Types whose `dir` doesn't mirror as a direction does (east and west swapped).
    #[serde(default)]
    pub mirror_dirs: Vec<MirrorDirs>,
    /// Vars holding how many tiles an atom covers (as a door's `width`), besides
    /// `bound_width` and `bound_height`. Atoms that cover more than one are listed to check:
    /// they stay at their own tile, so what they cover moves.
    #[serde(default)]
    pub tile_count_vars: Vec<String>,
}

/// The dirs some types get when mirrored left to right; other mirrors and turns follow from it.
/// Where several rules cover an atom, the one of the longest type path applies.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MirrorDirs {
    pub types: Vec<String>,
    /// Only atoms with these text vars (their own or their type's).
    #[serde(default)]
    pub when: BTreeMap<String, String>,
    /// Dir name to the dir name it becomes; a dir not named mirrors as a direction.
    pub dirs: BTreeMap<String, String>,
}

/// Lighting: how lit the map would be in game, from the lights the code gives atoms when they are
/// made, ignoring all that happens later (power, broken bulbs...). The light itself is worked out
/// as Aurora's static lighting does (`code/modules/lighting/lighting_static/`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lighting {
    /// Atoms on this plane or above are drawn over the darkness, unlit (`LIGHTING_PLANE`).
    pub plane: i32,
    /// The var making an atom block light (and sight) when true.
    pub opacity: String,
    /// Any atom (but areas) whose `system` var is the static light system lights up from these
    /// vars, as atoms do at init.
    pub range: String,
    pub power: String,
    pub color: String,
    pub system: VarIs,
    /// Areas: lights light a tile only if its area's `area_static` var is true, and every tile
    /// of an area gets `area_base_color` at `area_base_alpha` (0 to 255) on top.
    pub area_static: String,
    pub area_base_alpha: String,
    pub area_base_color: String,
    /// Light fixtures, whose light comes from vars of their own; the first rule covering a type
    /// applies, and the generic one above doesn't.
    #[serde(default)]
    pub fixtures: Vec<LightFixture>,
    /// Starlight that turfs give off; without it, none do.
    #[serde(default)]
    pub starlight: Option<Starlight>,
}

/// Starlight (Aurora's `update_starlight()`): turfs whose `turf_var` is true light up if their
/// area's `area_var` is true, or if they are of `space` (with subtypes) and one of the eight
/// tiles around has a turf of `next_to`. Its range, power and colour depend on where the ship is
/// in game; these are the ones used.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Starlight {
    pub range: f32,
    pub power: f32,
    pub color: String,
    pub turf_var: String,
    pub area_var: String,
    pub space: Vec<String>,
    pub next_to: Vec<String>,
}

/// A var holding a given number.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VarIs {
    pub var: String,
    pub value: i32,
}

/// Light fixtures (types with subtypes) that light up as `set_light(range, power, color)` from
/// these vars.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LightFixture {
    pub types: Vec<String>,
    pub range: String,
    pub power: String,
    pub color: String,
    /// Lit only when this holds (a working bulb).
    #[serde(default)]
    pub on: Option<VarIs>,
    /// When this var is true, the colour is one of the list in the area's `area_colors` var,
    /// picked by the fixture's place, so it stays the same.
    #[serde(default)]
    pub random_color: Option<String>,
    #[serde(default)]
    pub area_colors: Option<String>,
    /// Fixtures with `night_supported` true are in night mode when their own `night` var or
    /// their area's `area_night` var is true, and then light up from `night_range` and
    /// `night_power`.
    #[serde(default)]
    pub night: Option<NightMode>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NightMode {
    pub night_supported: String,
    pub night: String,
    pub area_night: String,
    pub night_range: String,
    pub night_power: String,
}

/// Access lists: vars whose values are lists of access ids, and the datums that give each id
/// its meaning. The ids are read from the code when the environment loads.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    /// The vars, e.g. `req_access`.
    pub vars: Vec<String>,
    /// The base type of the access datums; each subtype that isn't abstract is one access.
    pub datum: String,
    /// The datum var holding its id, a number.
    pub id_var: String,
    /// The datum var describing it, shown on hover.
    #[serde(default)]
    pub desc_var: Option<String>,
}

/// The pixel offsets of some types (with subtypes) by their `dir`; they replace the atom's own
/// `pixel_x` and `pixel_y`. Where several rules cover a type, the one of the longest type path
/// applies; a dir it doesn't name keeps the atom's own offsets.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PixelOffsets {
    pub types: Vec<String>,
    /// Dir name (`north`, `southeast`...) to `[pixel_x, pixel_y]`.
    #[serde(default)]
    pub offsets: BTreeMap<String, [i32; 2]>,
}

/// BYOND's dirs by name, as `[[pixel_offsets]]` names them.
pub const DIR_NAMES: [(&str, i32); 8] = [
    ("north", 1),
    ("south", 2),
    ("east", 4),
    ("west", 8),
    ("northeast", 5),
    ("northwest", 9),
    ("southeast", 6),
    ("southwest", 10),
];

/// Smoothing: an atom is drawn as four corners, each picked by which of its neighbours it smooths
/// with, as the game's `cardinal_smooth` does. What smooths with what is read from the code
/// (`smoothing_flags`, `smoothing_hints`, `canSmoothWith`); this says what the code can't.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Smoothing {
    /// The types (with subtypes) drawn smoothed.
    pub types: Vec<String>,
    /// Bits of `smoothing_flags`.
    pub flags: SmoothFlags,
    /// Bits of `smoothing_hints`.
    pub hints: SmoothHints,
    /// The icon holding the reinforcement overlays named by materials' `reinf_icon`.
    pub reinf_masks: String,
    /// The materials types get in `Initialize()`. The longest type path that covers an atom's
    /// type applies.
    #[serde(default)]
    pub materials: Vec<WallMaterial>,
    /// Map effects that put atoms on their tile at init, such as Aurora's window spawners. With
    /// smoothing on they are drawn as what they put there, smoothed, and their neighbours smooth
    /// with that.
    #[serde(default)]
    pub spawners: Vec<Spawner>,
    /// Tables, joined to the tables around them; without it, they are drawn as they are.
    #[serde(default)]
    pub tables: Option<Tables>,
}

/// Tables: each quarter is drawn by which of the eight tables around it it joins, from its
/// material, as Aurora's table `update_icon()` and `update_connections()` draw them. The vars
/// read from the code (`flipped`, `carpeted`, and the material's `icon_base`, `table_icon`,
/// `icon_colour`, `reinf_icon` and `name`) are those of that code.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tables {
    /// The table types, with subtypes. Those whose `flipped` isn't 0 (flipped tables, racks) are
    /// drawn as they are.
    pub types: Vec<String>,
    /// The icon tables get in `Initialize()`: their frames, carpet, and the corners of materials
    /// without a `table_icon`.
    pub icon: String,
    /// The icon of reinforcement corners.
    pub reinf_icon: String,
    /// The var holding the material (a material type, or a material's `name`).
    pub material: String,
    /// The var holding the reinforcing material.
    pub reinforced: String,
    /// The type whose subtypes are the materials.
    pub materials: String,
    /// Windows (with subtypes), which keep tables from joining across them: one whose `dir` is
    /// diagonal fills its tile, others close the side they face.
    pub windows: Vec<String>,
}
/// A map effect drawn as the atoms it spawns.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spawner {
    /// The spawner types, with subtypes.
    pub types: Vec<String>,
    /// The var that must be true for it to be drawn as what it spawns; otherwise it is drawn as
    /// itself.
    pub when: String,
    /// What it spawns.
    pub parts: Vec<SpawnedPart>,
    /// Otherwise (when `when` is false), the var holding the type it puts on each side of its
    /// tile without another such spawner, facing that side (quarter windows). Only tables look
    /// at those.
    #[serde(default)]
    pub quarter: Option<String>,
}

/// One atom a spawner puts on its tile.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpawnedPart {
    /// The var holding the atom's type.
    pub path: String,
    /// The var that must be true for it to be spawned; it always is without one.
    #[serde(default)]
    pub when: Option<String>,
    /// Vars that hold the colour it gets; the first that is set wins. Without any, it has its
    /// type's colour.
    #[serde(default)]
    pub color: Vec<String>,
}

/// Doors drawn from their paint vars, as Aurora's airlock `set_airlock_overlays()` draws them: their
/// icon's closed or open state, then overlays tinted with their colours. Markers on their tile
/// change those colours first.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorPaint {
    /// The door types, with subtypes.
    pub doors: Vec<String>,
    /// The state of the door and of each overlay when it is closed (`density` true) and open.
    pub closed_state: String,
    pub open_state: String,
    /// A colour var with this value counts as unset.
    #[serde(default)]
    pub none: Option<String>,
    /// The overlays, the first at the bottom.
    pub layers: Vec<DoorLayer>,
    /// Markers that paint the doors on their tile, in the order they are on it.
    #[serde(default)]
    pub markers: Vec<PaintMarker>,
}

/// An overlay of a painted door.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorLayer {
    /// The door var holding the overlay's icon.
    pub icon: String,
    /// The door var holding its colour; untinted if unset.
    #[serde(default)]
    pub color: Option<String>,
    /// Door vars that must all be set (true, and not `none`) for it to be drawn.
    #[serde(default)]
    pub when: Vec<String>,
    /// Door vars that must all be unset.
    #[serde(default)]
    pub unless: Vec<String>,
}

/// A marker that paints the doors on its tile.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaintMarker {
    /// The marker types, with subtypes. Where several rules cover a marker, the one of the longest
    /// type path decides each door var it names.
    pub types: Vec<String>,
    /// Door var to the marker vars that set it; the first set one wins, and with none set the door
    /// var is left as it is.
    pub sets: BTreeMap<String, Vec<String>>,
}

/// The bits of `smoothing_flags` that matter here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmoothFlags {
    /// Smooths with exactly the types of `canSmoothWith`.
    pub exact: i32,
    /// Smooths with the types of `canSmoothWith` and their subtypes.
    pub subtypes: i32,
    /// The edge of the map counts as a neighbour it smooths with.
    pub border: i32,
}

/// The bits of `smoothing_hints` that matter here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SmoothHints {
    /// Smooths with turfs only.
    pub only_turfs: i32,
    /// The full corner states (`1-f`...) aren't drawn.
    pub cut_f: i32,
}

/// The material, and reinforcing material, some types (with subtypes) get in `Initialize()`. A
/// material's `wall_icon` replaces the type's icon, its `wall_colour` is the colour unless the
/// atom has one, and the reinforcing one adds its overlay.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WallMaterial {
    pub types: Vec<String>,
    /// The material's type, e.g. `/singleton/material/steel`.
    pub material: String,
    #[serde(default)]
    pub reinforced: Option<String>,
    /// Replaces `canSmoothWith`, for types whose `Initialize()` sets it.
    #[serde(default)]
    pub smooth_with: Option<Vec<String>>,
}

/// Map comments: atoms (of `types`, with subtypes) whose `name` and `desc` are written on the map.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocComments {
    pub types: Vec<String>,
    /// The var holding the text height of `desc`, in map pixels (32 is a tile).
    pub size_var: String,
    /// Where the top left of the text goes, in pixels from the bottom left of the atom's tile:
    /// x to the right, y upwards. The atom's own pixel offsets are added.
    #[serde(default)]
    pub offset: [i32; 2],
}

/// Autodecals' types. A colour is a type right under `base` that has both subtypes; its `dir`
/// picks which quarters of a tile it paints, as Aurora's corner decals do.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoDecals {
    pub base: String,
    /// The subpath of a colour's decal of two opposite quarters.
    pub diagonal: String,
    /// The subpath of a colour's decal of three quarters.
    pub full: String,
    /// Markings on and around doors, an option of a run.
    #[serde(default)]
    pub doors: Option<DoorMarkings>,
}

/// Autodecals' door markings. A colour is a name that all three decals have a type of right under
/// them (`<hatch>/<colour>`...). The outline's `dir` is the side of its tile the door is on.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoorMarkings {
    /// The doors, with subtypes.
    pub door: String,
    /// Goes on the door's tile.
    pub hatch: String,
    /// Goes on the tiles the door opens onto.
    pub outline: String,
    /// Half a side of a tile, along the walls beside the door.
    pub segment: String,
    /// The hatch's `dir` for a door's, by direction name (`north`...).
    pub hatch_dirs: BTreeMap<String, u8>,
    /// The segment's `dir` for each half side, as `<side>_<half>`: `north_west` is the west half of
    /// the north side.
    pub segment_dirs: BTreeMap<String, u8>,
}

/// Autopipe's rules. Pipes come in families (supply, scrubbers...), each with a type per shape and
/// variant (hidden, visible) at `<shape>/<variant>[/<family>]`. A 4-way manifold of a family marks
/// a pipe to be given the shape its neighbours call for.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Autopipe {
    /// Straight and bent pipes.
    pub simple: String,
    /// Three-way manifolds.
    pub manifold: String,
    /// Four-way manifolds, the markers.
    pub manifold4w: String,
    pub variants: Vec<String>,
    /// Family names; `""` for the pipes of no particular family, at `<shape>/<variant>`.
    pub families: Vec<String>,
    /// The var holding the bits of an atom's kinds of connection: two atoms connect only if they
    /// share one.
    pub connect_var: String,
    /// Which sides the types that connect to pipes are open on. The longest type path that
    /// covers an atom's type applies.
    pub ports: Vec<PortRule>,
    /// How routing lays new pipes; without it, there is none.
    #[serde(default)]
    pub route: Option<Route>,
}

/// Routing's rules: which devices are connected, and what it costs to lay a pipe on a tile.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// The cost of a tile whose turf no rule of `costs` covers.
    pub cost: u32,
    /// Costs of other tiles by their turf; the first rule that covers it applies.
    #[serde(default)]
    pub costs: Vec<TurfCost>,
    /// Tiles holding any of these types (with subtypes) are crossed only if there is no other
    /// way, and then as few as can be.
    #[serde(default)]
    pub avoid: Vec<String>,
    /// What is connected, and by which family. The longest type path that covers an atom's type
    /// applies.
    pub devices: Vec<DeviceRule>,
}

/// What laying a pipe on some turfs (with subtypes) costs.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurfCost {
    pub types: Vec<String>,
    pub cost: u32,
}

/// Devices (with subtypes) that routing connects.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeviceRule {
    pub types: Vec<String>,
    /// One of the families.
    pub family: String,
}

/// The ports of some types, with their subtypes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortRule {
    pub types: Vec<String>,
    pub shape: PortShape,
    /// For [`PortShape::Vars`]: the vars of the north, south, east and west ports, each open if
    /// its var is above 0.
    #[serde(default)]
    pub vars: Vec<String>,
}

/// Which sides an atom is open on, by its `dir`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PortShape {
    /// A pipe piece: straight along a cardinal dir, bent for a diagonal one.
    Segment,
    /// Every side but `dir`.
    Manifold,
    /// All four sides.
    All,
    /// `dir`.
    Forward,
    /// Opposite `dir`.
    Backward,
    /// `dir` and opposite it.
    Axis,
    /// `dir`, opposite it, and a quarter turn clockwise from it.
    Tee,
    /// `dir`, opposite it, and a quarter turn anticlockwise from it.
    TeeMirrored,
    /// A pipe to another z-level: `dir`, or for a diagonal one the side Aurora gives it.
    ZPipe,
    /// As the rule's `vars` say.
    Vars,
}

/// Autowire's rules. Cables are the subtypes of `cable`; the sides one joins are its `icon_state`,
/// `"d1-d2"` (0 for the middle of the tile), and cables of one `color` var belong together. A cable
/// whose `icon_state` is `marker_state` is a marker, replaced by the cables its neighbours call for,
/// taken from the types beside it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Autowire {
    pub cable: String,
    pub marker_state: String,
    /// APC types (with subtypes), which need a knot under them to be connected.
    #[serde(default)]
    pub apcs: Vec<String>,
    /// How routing lays new cables; without it, there is none.
    #[serde(default)]
    pub route: Option<WireRoute>,
}

/// Cable routing's rules: what it costs to lay a cable on a tile, as [`Route`]'s.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WireRoute {
    /// The cost of a tile whose turf no rule of `costs` covers.
    pub cost: u32,
    /// Costs of other tiles by their turf; the first rule that covers it applies.
    #[serde(default)]
    pub costs: Vec<TurfCost>,
    /// Tiles holding any of these types (with subtypes) are crossed only if there is no other
    /// way, and then as few as can be.
    #[serde(default)]
    pub avoid: Vec<String>,
}

/// The types that stop Select Room's flood fill: a tile holding one is a room boundary.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectRoom {
    /// Boundary types, with their subtypes.
    #[serde(default)]
    pub stop: Vec<String>,
    /// Types, with their subtypes, taken back out of `stop` (e.g. firedoors among doors).
    #[serde(default)]
    pub except: Vec<String>,
}

/// What screenshots do differently from the map view.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screenshot {
    /// Types, with their subtypes, that screenshots don't draw: those the view draws only to show
    /// that there is nothing, such as Aurora's `/turf/template_noop`.
    #[serde(default)]
    pub blank: Vec<String>,
}

/// A named group of types the environment panel can hide or show at once, e.g. all pipes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterPreset {
    pub name: String,
    /// Types it covers, with their subtypes.
    pub paths: Vec<String>,
}

impl CodebaseConfig {
    /// Parses a config. `source` names it in errors.
    pub fn parse(text: &str, source: &str) -> Result<CodebaseConfig, EnvError> {
        let error = |message: String| EnvError::Config {
            file: source.to_owned(),
            message,
        };
        let config: CodebaseConfig = toml::from_str(text).map_err(|e| error(e.to_string()))?;
        if config.version != CONFIG_VERSION {
            return Err(error(format!(
                "version {} is not supported (expected {CONFIG_VERSION})",
                config.version
            )));
        }
        for filter in &config.filters {
            if let Some(path) = filter.paths.iter().find(|p| !p.starts_with('/')) {
                return Err(error(format!(
                    "filter {:?}: {path:?} is not a type path",
                    filter.name
                )));
            }
        }
        let room = &config.select_room;
        if let Some(path) = room
            .stop
            .iter()
            .chain(&room.except)
            .find(|p| !p.starts_with('/'))
        {
            return Err(error(format!("select_room: {path:?} is not a type path")));
        }
        if let Some(access) = &config.access
            && !access.datum.starts_with('/')
        {
            return Err(error(format!(
                "access: {:?} is not a type path",
                access.datum
            )));
        }
        if let Some(path) = config.screenshot.blank.iter().find(|p| !p.starts_with('/')) {
            return Err(error(format!("screenshot: {path:?} is not a type path")));
        }
        if let Some(lighting) = &config.lighting {
            let starlight = lighting.starlight.iter();
            let types = (lighting.fixtures.iter().flat_map(|rule| &rule.types))
                .chain(starlight.flat_map(|star| star.space.iter().chain(&star.next_to)));
            if let Some(path) = types.into_iter().find(|p| !p.starts_with('/')) {
                return Err(error(format!("lighting: {path:?} is not a type path")));
            }
            if let Some(rule) = lighting
                .fixtures
                .iter()
                .find(|rule| rule.random_color.is_some() != rule.area_colors.is_some())
            {
                return Err(error(format!(
                    "lighting: fixtures {:?} need both random_color and area_colors, or neither",
                    rule.types
                )));
            }
        }
        if let Some(pipes) = &config.autopipe {
            let shapes = [&pipes.simple, &pipes.manifold, &pipes.manifold4w];
            let types = pipes.ports.iter().flat_map(|rule| &rule.types);
            if let Some(path) = shapes
                .into_iter()
                .chain(types)
                .find(|p| !p.starts_with('/'))
            {
                return Err(error(format!("autopipe: {path:?} is not a type path")));
            }
            if pipes
                .ports
                .iter()
                .any(|rule| (rule.shape == PortShape::Vars) != (rule.vars.len() == 4))
            {
                return Err(error(
                    "autopipe: shape \"vars\", and only it, takes four vars".to_owned(),
                ));
            }
            if let Some(route) = &pipes.route {
                let types = route
                    .devices
                    .iter()
                    .flat_map(|rule| &rule.types)
                    .chain(route.costs.iter().flat_map(|rule| &rule.types))
                    .chain(&route.avoid);
                if let Some(path) = types.into_iter().find(|p| !p.starts_with('/')) {
                    return Err(error(format!(
                        "autopipe.route: {path:?} is not a type path"
                    )));
                }
                if let Some(rule) = route
                    .devices
                    .iter()
                    .find(|rule| !pipes.families.contains(&rule.family))
                {
                    return Err(error(format!(
                        "autopipe.route: {:?} is not one of the families",
                        rule.family
                    )));
                }
            }
        }
        if let Some(wires) = &config.autowire {
            let route = wires.route.iter().flat_map(|route| {
                route
                    .costs
                    .iter()
                    .flat_map(|rule| &rule.types)
                    .chain(&route.avoid)
            });
            if let Some(path) = std::iter::once(&wires.cable)
                .chain(&wires.apcs)
                .chain(route)
                .find(|p| !p.starts_with('/'))
            {
                return Err(error(format!("autowire: {path:?} is not a type path")));
            }
        }
        if let Some(decals) = &config.autodecals {
            if !decals.base.starts_with('/') {
                return Err(error(format!(
                    "autodecals: {:?} is not a type path",
                    decals.base
                )));
            }
            if let Some(subpath) = [&decals.diagonal, &decals.full]
                .into_iter()
                .find(|s| s.is_empty() || s.starts_with('/'))
            {
                return Err(error(format!("autodecals: {subpath:?} is not a subpath")));
            }
            if let Some(doors) = &decals.doors {
                if let Some(path) = [&doors.door, &doors.hatch, &doors.outline, &doors.segment]
                    .into_iter()
                    .find(|p| !p.starts_with('/'))
                {
                    return Err(error(format!(
                        "autodecals.doors: {path:?} is not a type path"
                    )));
                }
                const SIDES: [&str; 4] = ["north", "south", "east", "west"];
                if let Some(side) = SIDES.iter().find(|s| !doors.hatch_dirs.contains_key(**s)) {
                    return Err(error(format!("autodecals.doors.hatch_dirs: no {side}")));
                }
                let halves = [
                    "north_west",
                    "north_east",
                    "south_west",
                    "south_east",
                    "east_north",
                    "east_south",
                    "west_north",
                    "west_south",
                ];
                if let Some(half) = halves
                    .iter()
                    .find(|h| !doors.segment_dirs.contains_key(**h))
                {
                    return Err(error(format!("autodecals.doors.segment_dirs: no {half}")));
                }
            }
        }
        if let Some(smoothing) = &config.smoothing {
            let materials = smoothing.materials.iter().flat_map(|rule| {
                rule.types
                    .iter()
                    .chain([&rule.material])
                    .chain(&rule.reinforced)
                    .chain(rule.smooth_with.iter().flatten())
            });
            let spawners = smoothing.spawners.iter().flat_map(|rule| &rule.types);
            let tables = smoothing.tables.iter().flat_map(|tables| {
                tables
                    .types
                    .iter()
                    .chain(&tables.windows)
                    .chain([&tables.materials])
            });
            if let Some(path) = smoothing
                .types
                .iter()
                .chain(materials)
                .chain(spawners)
                .chain(tables)
                .find(|p| !p.starts_with('/'))
            {
                return Err(error(format!("smoothing: {path:?} is not a type path")));
            }
        }
        for rule in &config.pixel_offsets {
            if let Some(path) = rule.types.iter().find(|p| !p.starts_with('/')) {
                return Err(error(format!("pixel_offsets: {path:?} is not a type path")));
            }
            if let Some(dir) = rule
                .offsets
                .keys()
                .find(|dir| !DIR_NAMES.iter().any(|(name, _)| name == dir))
            {
                return Err(error(format!("pixel_offsets: {dir:?} is not a dir")));
            }
        }
        let orient = &config.orient;
        let mirror_dirs = orient.mirror_dirs.iter().flat_map(|rule| &rule.types);
        if let Some(path) = (orient.cables.iter())
            .chain(orient.mirror_pairs.iter().flatten())
            .chain(mirror_dirs)
            .find(|p| !p.starts_with('/'))
        {
            return Err(error(format!("orient: {path:?} is not a type path")));
        }
        let is_dir = |name: &String| DIR_NAMES.iter().any(|(dir, _)| dir == name);
        for rule in &orient.mirror_dirs {
            if let Some(dir) = (rule.dirs.iter())
                .flat_map(|(from, to)| [from, to])
                .find(|dir| !is_dir(dir))
            {
                return Err(error(format!("orient: {dir:?} is not a dir")));
            }
        }
        if let Some(paint) = &config.door_paint {
            let markers = paint.markers.iter().flat_map(|rule| &rule.types);
            if let Some(path) = paint
                .doors
                .iter()
                .chain(markers)
                .find(|p| !p.starts_with('/'))
            {
                return Err(error(format!("door_paint: {path:?} is not a type path")));
            }
        }
        Ok(config)
    }

    /// Reads a config file.
    pub fn load(path: &Path) -> Result<CodebaseConfig, EnvError> {
        let source = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|e| EnvError::Config {
            file: source.clone(),
            message: e.to_string(),
        })?;
        CodebaseConfig::parse(&text, &source)
    }

    /// The configs built into the program.
    pub fn builtin() -> Vec<CodebaseConfig> {
        BUILTIN
            .iter()
            .map(|(name, text)| {
                CodebaseConfig::parse(text, name).expect("built-in configs are tested to parse")
            })
            .collect()
    }

    /// The built-in config for a `.dme`, matched by file name.
    pub fn for_dme(dme: &Path) -> Option<CodebaseConfig> {
        let file_name = dme.file_name()?.to_str()?;
        CodebaseConfig::builtin()
            .into_iter()
            .find(|config| config.dme.eq_ignore_ascii_case(file_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_configs_parse() {
        for (name, text) in BUILTIN {
            CodebaseConfig::parse(text, name).unwrap();
        }
    }

    #[test]
    fn aurora_is_picked_by_dme_name() {
        let config = CodebaseConfig::for_dme(Path::new("D:/Git/Aurora.3/AuroraStation.dme"));
        assert_eq!(config.unwrap().name, "Aurora");
        assert!(CodebaseConfig::for_dme(Path::new("tgstation.dme")).is_none());
    }

    #[test]
    fn unknown_keys_and_versions_are_rejected() {
        let ok = "version = 1\nname = \"X\"\ndme = \"x.dme\"\n";
        assert!(CodebaseConfig::parse(ok, "test").is_ok());
        let typo = format!("{ok}walls = []\n");
        assert!(CodebaseConfig::parse(&typo, "test").is_err());
        let future = ok.replace("version = 1", "version = 2");
        let error = CodebaseConfig::parse(&future, "test").unwrap_err();
        assert!(error.to_string().contains("version 2"), "{error}");
    }

    #[test]
    fn filters() {
        let ok = "version = 1
name = \"X\"
dme = \"x.dme\"
";
        assert!(
            CodebaseConfig::parse(ok, "test")
                .unwrap()
                .filters
                .is_empty()
        );
        let with = format!(
            "{ok}[[filters]]
name = \"Pipes\"
paths = [\"/obj/pipe\"]
"
        );
        let config = CodebaseConfig::parse(&with, "test").unwrap();
        assert_eq!(
            config.filters,
            [FilterPreset {
                name: "Pipes".to_owned(),
                paths: vec!["/obj/pipe".to_owned()],
            }]
        );
        let bad = with.replace("\"/obj/pipe\"", "\"obj/pipe\"");
        assert!(CodebaseConfig::parse(&bad, "test").is_err());
        let aurora = CodebaseConfig::for_dme(Path::new("aurorastation.dme")).unwrap();
        assert!(aurora.filters.iter().any(|f| f.name == "Pipes"));
    }

    #[test]
    fn screenshot() {
        let ok = "version = 1\nname = \"X\"\ndme = \"x.dme\"\n";
        let config = CodebaseConfig::parse(ok, "test").unwrap();
        assert_eq!(config.screenshot, Screenshot::default());
        let with = format!("{ok}[screenshot]\nblank = [\"/turf/nothing\"]\n");
        let config = CodebaseConfig::parse(&with, "test").unwrap();
        assert_eq!(config.screenshot.blank, ["/turf/nothing"]);
        let bad = with.replace("\"/turf/nothing\"", "\"nothing\"");
        assert!(CodebaseConfig::parse(&bad, "test").is_err());
        let aurora = CodebaseConfig::for_dme(Path::new("aurorastation.dme")).unwrap();
        assert_eq!(aurora.screenshot.blank, ["/turf/template_noop"]);
    }

    #[test]
    fn smoothing() {
        let ok = "version = 1\nname = \"X\"\ndme = \"x.dme\"\n";
        assert_eq!(CodebaseConfig::parse(ok, "test").unwrap().smoothing, None);
        let with = format!(
            "{ok}[smoothing]
types = [\"/turf/wall\"]
flags = {{ exact = 2, subtypes = 4, border = 16 }}
hints = {{ only_turfs = 2, cut_f = 1 }}
reinf_masks = \"masks.dmi\"
[[smoothing.materials]]
types = [\"/turf/wall/r\"]
material = \"/material/steel\"
reinforced = \"/material/plasteel\"
smooth_with = [\"/turf/wall/r\"]
"
        );
        let smoothing = CodebaseConfig::parse(&with, "test")
            .unwrap()
            .smoothing
            .unwrap();
        assert_eq!(smoothing.flags.subtypes, 4);
        assert_eq!(smoothing.hints.cut_f, 1);
        assert_eq!(
            smoothing.materials[0].reinforced.as_deref(),
            Some("/material/plasteel")
        );
        let bad = with.replace("\"/material/plasteel\"", "\"plasteel\"");
        assert!(CodebaseConfig::parse(&bad, "test").is_err());
        let aurora = CodebaseConfig::for_dme(Path::new("aurorastation.dme")).unwrap();
        assert!(aurora.smoothing.is_some());
    }

    #[test]
    fn select_room() {
        let ok = "version = 1
name = \"X\"
dme = \"x.dme\"
";
        let config = CodebaseConfig::parse(ok, "test").unwrap();
        assert_eq!(config.select_room, SelectRoom::default());
        let with = format!(
            "{ok}[select_room]
stop = [\"/turf/wall\"]
except = [\"/turf/wall/fake\"]
"
        );
        let config = CodebaseConfig::parse(&with, "test").unwrap();
        assert_eq!(config.select_room.stop, ["/turf/wall"]);
        assert_eq!(config.select_room.except, ["/turf/wall/fake"]);
        assert!(
            CodebaseConfig::parse(&with.replace("\"/turf/wall/fake\"", "\"fake\""), "test")
                .is_err()
        );
        let aurora = CodebaseConfig::for_dme(Path::new("aurorastation.dme")).unwrap();
        assert!(!aurora.select_room.stop.is_empty());
    }

    #[test]
    fn orient() {
        let ok = "version = 1
name = \"X\"
dme = \"x.dme\"
";
        assert_eq!(
            CodebaseConfig::parse(ok, "test").unwrap().orient,
            Orient::default()
        );
        let with = format!(
            "{ok}[orient]
cables = [\"/obj/cable\"]
mirror_pairs = [[\"/obj/valve\", \"/obj/valve/mirrored\"]]
[[orient.mirror_dirs]]
types = [\"/obj/decal\"]
when = {{ blend_state = \"corner\" }}
dirs = {{ north = \"east\" }}
"
        );
        let config = CodebaseConfig::parse(&with, "test").unwrap();
        assert_eq!(config.orient.cables, ["/obj/cable"]);
        assert_eq!(config.orient.mirror_dirs[0].dirs["north"], "east");
        let bad_dir = with.replace("\"east\"", "\"up\"");
        assert!(CodebaseConfig::parse(&bad_dir, "test").is_err());
        let bad_path = with.replace("\"/obj/valve/mirrored\"", "\"mirrored\"");
        assert!(CodebaseConfig::parse(&bad_path, "test").is_err());
        let aurora = CodebaseConfig::for_dme(Path::new("aurorastation.dme")).unwrap();
        assert!(!aurora.orient.mirror_dirs.is_empty());
    }
}
