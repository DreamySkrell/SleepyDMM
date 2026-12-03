//! The compile-time vars an atom is drawn with.

use dreammaker::constants::Constant;
use sleepydmm_map::Prefab;

use crate::environment::{Environment, VarValue, is_subpath};

/// What drawing a map instance needs, resolved from its own vars and its type's.
///
/// Only compile-time values are known (see `DESIGN.md`, "Non-goals"). A var set to an expression
/// the parser can't evaluate reads as unset, as in StrongDMM, and is listed in `not_constant`.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderVars {
    /// The icon file, relative to the `.dme`'s folder. `None` if the atom has no icon.
    pub icon: Option<String>,
    pub icon_state: String,
    /// The raw `dir` value (BYOND's bit flags: 1 north, 2 south, 4 east, 8 west).
    pub dir: i32,
    /// Offset in pixels: `pixel_x + pixel_w + step_x`, as StrongDMM draws it.
    pub offset_x: i32,
    /// Offset in pixels, upwards: `pixel_y + pixel_z + step_y`.
    pub offset_y: i32,
    pub plane: i32,
    pub layer: f32,
    /// Multiplied into the sprite: RGB from `color`, A from `alpha`.
    pub color: [u8; 4],
    /// The prefab's type is not in the codebase.
    pub unknown_type: bool,
    /// Render vars that are set to an expression the parser couldn't evaluate.
    pub not_constant: Vec<&'static str>,
}

/// Default `dir`: south.
pub const SOUTH: i32 = 2;

impl Environment {
    /// Resolves the vars a map instance is drawn with.
    pub fn render_vars(&self, prefab: &Prefab) -> RenderVars {
        let mut not_constant = Vec::new();
        let mut get = |name: &'static str| match self.instance_var(prefab, name) {
            VarValue::Value(value) => Some(value),
            VarValue::NotConstant => {
                not_constant.push(name);
                None
            }
            VarValue::Missing => None,
        };
        let int = |value: Option<&Constant>| value.and_then(Constant::to_int);

        let icon = get("icon")
            .and_then(Constant::as_path_str)
            .filter(|icon| !icon.is_empty())
            .map(str::to_owned);
        let icon_state = get("icon_state")
            .and_then(Constant::as_str)
            .unwrap_or_default()
            .to_owned();
        let dir = int(get("dir")).unwrap_or(SOUTH);
        let offset_x = [get("pixel_x"), get("pixel_w"), get("step_x")]
            .into_iter()
            .filter_map(int)
            .sum();
        let offset_y = [get("pixel_y"), get("pixel_z"), get("step_y")]
            .into_iter()
            .filter_map(int)
            .sum();
        let plane = int(get("plane")).unwrap_or(0);
        let layer = get("layer").and_then(Constant::to_float).unwrap_or(0.0);
        let alpha = match get("alpha").and_then(Constant::to_float) {
            Some(alpha) => alpha.clamp(0.0, 255.0) as u8,
            None => 255,
        };
        let [r, g, b] = get("color")
            .and_then(Constant::as_str)
            .and_then(parse_color)
            .unwrap_or([255, 255, 255]);

        RenderVars {
            icon,
            icon_state,
            dir,
            offset_x,
            offset_y,
            plane,
            layer,
            color: [r, g, b, alpha],
            unknown_type: self.find(&prefab.path).is_none(),
            not_constant,
        }
    }
}

/// Where an atom is drawn relative to others: lower draws first.
///
/// As StrongDMM (`unit.go`, `countLayer`): plane, then layer, then objs above mobs above everything
/// else. Layers above 5000 have BYOND's special offsets (`EFFECTS_LAYER` 5000, `TOPDOWN_LAYER`
/// 10000, `BACKGROUND_LAYER` 20000) removed first. StrongDMM adds these up into one number
/// (`plane * 10000 + layer * 1000 + 100 for objs, 10 for mobs`), so an obj at layer 3 ties a turf
/// at layer 3.1 and draws over a mob at 3.05; here they are compared in turn instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DrawOrder {
    pub plane: i32,
    pub layer: f32,
    /// 2 for objs, 1 for mobs, 0 for the rest.
    pub kind: u8,
}

impl Eq for DrawOrder {}

impl PartialOrd for DrawOrder {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for DrawOrder {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.plane
            .cmp(&other.plane)
            .then(self.layer.total_cmp(&other.layer))
            .then(self.kind.cmp(&other.kind))
    }
}

impl RenderVars {
    /// The draw order of an atom with these vars; `path` is its type path.
    pub fn draw_order(&self, path: &str) -> DrawOrder {
        let mut layer = self.layer;
        for offset in [20000.0, 10000.0, 5000.0] {
            if layer > offset {
                layer -= offset;
            }
        }
        let kind = if is_subpath(path, "/obj") {
            2
        } else if is_subpath(path, "/mob") {
            1
        } else {
            0
        };
        DrawOrder {
            plane: self.plane,
            layer,
            kind,
        }
    }
}

/// Parses a DM colour string: `#rgb`, `#rrggbb`, `#rrggbbaa` (alpha ignored, `alpha` is used
/// instead) or one of DM's named colours. Colour matrices (lists) aren't strings, so they and
/// anything unrecognised give `None`, which draws untinted.
pub fn parse_color(text: &str) -> Option<[u8; 3]> {
    if let Some(hex) = text.strip_prefix('#') {
        let digit = |i: usize| {
            hex.as_bytes()
                .get(i)
                .and_then(|&c| (c as char).to_digit(16))
                .map(|d| d as u8)
        };
        let byte = |i: usize| Some(digit(i)? * 16 + digit(i + 1)?);
        return match hex.len() {
            3 => Some([digit(0)? * 17, digit(1)? * 17, digit(2)? * 17]),
            6 | 8 => Some([byte(0)?, byte(2)?, byte(4)?]),
            _ => None,
        };
    }
    // From "tags (text)" in the DM reference, as SpacemanDMM's minimap has them.
    Some(match text.to_ascii_lowercase().as_str() {
        "black" => [0, 0, 0],
        "silver" => [0xc0, 0xc0, 0xc0],
        "gray" | "grey" => [0x80, 0x80, 0x80],
        "white" => [0xff, 0xff, 0xff],
        "maroon" => [0x80, 0, 0],
        "red" => [0xff, 0, 0],
        "purple" => [0x80, 0, 0x80],
        "fuchsia" | "magenta" => [0xff, 0, 0xff],
        "green" => [0, 0xc0, 0],
        "lime" => [0, 0xff, 0],
        "olive" | "gold" => [0x80, 0x80, 0],
        "yellow" => [0xff, 0xff, 0],
        "navy" => [0, 0, 0x80],
        "blue" => [0, 0, 0xff],
        "teal" => [0, 0x80, 0x80],
        "aqua" | "cyan" => [0, 0xff, 0xff],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(plane: i32, layer: f32) -> RenderVars {
        RenderVars {
            icon: None,
            icon_state: String::new(),
            dir: SOUTH,
            offset_x: 0,
            offset_y: 0,
            plane,
            layer,
            color: [255; 4],
            unknown_type: false,
            not_constant: Vec::new(),
        }
    }

    #[test]
    fn draw_order() {
        let order = |plane, layer, path| at(plane, layer).draw_order(path);
        // Plane first, then layer.
        assert!(order(-1, 9.0, "/obj/a") < order(0, 1.0, "/area/a"));
        assert!(order(0, 2.0, "/turf/a") < order(0, 2.5, "/turf/b"));
        // Same layer: other < mob < obj.
        assert!(order(0, 3.0, "/turf/a") < order(0, 3.0, "/mob/a"));
        assert!(order(0, 3.0, "/mob/a") < order(0, 3.0, "/obj/a"));
        // Layer beats kind, however close (StrongDMM's single number ties these).
        assert!(order(0, 3.0, "/obj/a") < order(0, 3.1, "/turf/a"));
        assert!(order(0, 3.0, "/obj/a") < order(0, 3.05, "/mob/a"));
        // Special layer offsets are removed.
        assert_eq!(order(0, 5003.0, "/area/a"), order(0, 3.0, "/area/a"));
        assert_eq!(order(0, 20004.0, "/area/a"), order(0, 4.0, "/area/a"));
    }

    #[test]
    fn colors() {
        assert_eq!(parse_color("#fff"), Some([255, 255, 255]));
        assert_eq!(parse_color("#1a2B3c"), Some([0x1a, 0x2b, 0x3c]));
        assert_eq!(parse_color("#1a2b3c80"), Some([0x1a, 0x2b, 0x3c]));
        assert_eq!(parse_color("Red"), Some([255, 0, 0]));
        assert_eq!(parse_color("#12"), None);
        assert_eq!(parse_color("#ggg"), None);
        assert_eq!(parse_color("not a colour"), None);
    }
}
