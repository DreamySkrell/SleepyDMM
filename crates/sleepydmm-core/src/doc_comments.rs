//! Map comments: atoms whose `name` and `desc` are written on the map, for mappers to explain
//! things in place. Which types they are comes from the codebase config.

use sleepydmm_env::{DocComments, Environment};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab, is_subtype};

use crate::view::{AtomFilter, Point, Quad, Visibility, tile_rect};

/// The text height used if the size var holds no number.
const DEFAULT_SIZE: f32 = 16.0;
const MAX_SIZE: f32 = 512.0;

// How comments look, in the map view and in screenshots alike.

/// The name's height, as a multiple of the desc's.
pub const TITLE_SCALE: f32 = 1.25;
pub const TITLE_COLOR: [u8; 3] = [255, 215, 0];
pub const TEXT_COLOR: [u8; 3] = [255, 255, 255];
/// The opacity of the black box behind the text.
pub const BOX_ALPHA: u8 = 225;
/// The box's margin around the text, and the rounding of its corners, as a share of the desc's
/// height.
pub const MARGIN: f32 = 0.25;

/// One comment to write on the map.
#[derive(Debug, Clone, PartialEq)]
pub struct DocComment {
    pub coord: Coord3,
    /// The atom's `name`, as it reads.
    pub title: String,
    /// Its `desc`, as it reads, with its line breaks.
    pub text: String,
    /// The text height of `text`, in world pixels.
    pub size: f32,
    /// The top left of the writing, in world pixels.
    pub anchor: Point,
}

/// The comments on z-level `z` whose atoms the filters show.
pub fn doc_comments(
    map: &GridMap,
    z: i32,
    env: &Environment,
    config: &DocComments,
    visibility: &Visibility,
    atom_filter: &AtomFilter,
) -> Vec<DocComment> {
    let size = map.size();
    let mut found = Vec::new();
    if !(1..=size.z).contains(&z) {
        return found;
    }
    for y in 1..=size.y {
        for x in 1..=size.x {
            let coord = Coord3::new(x, y, z);
            let Some(tile) = map.grid().get(coord) else {
                continue;
            };
            for (index, prefab) in tile.prefabs.iter().enumerate() {
                if !is_comment(config, &prefab.path)
                    || !visibility.is_visible(&prefab.path)
                    || atom_filter.hides(coord, index, &prefab.path)
                {
                    continue;
                }
                let vars = env.render_vars(prefab);
                let [dx, dy] = config.offset;
                let tile = tile_rect(x, y, size);
                found.push(DocComment {
                    coord,
                    title: string_var(env, prefab, "name"),
                    text: string_var(env, prefab, "desc"),
                    size: text_size(env, prefab, &config.size_var),
                    anchor: Point::new(
                        tile.min.x + (dx + vars.offset_x) as f32,
                        tile.max.y - (dy + vars.offset_y) as f32,
                    ),
                });
            }
        }
    }
    found
}

/// True if atoms of type `path` are map comments.
pub fn is_comment(config: &DocComments, path: &str) -> bool {
    config.types.iter().any(|base| is_subtype(path, base))
}

/// `quads`, drawn from z-level `z` of `map`, without those of map comments: a level drawn below
/// the one on show (multi-Z) leaves out its comments' sprites, as their text is written only on
/// their own level. `None` if none of the quads is a comment's.
pub fn without_comments(
    map: &GridMap,
    z: i32,
    config: &DocComments,
    quads: &[Quad],
) -> Option<Vec<Quad>> {
    let comment = |quad: &Quad| {
        let [x, y] = quad.tile;
        map.grid()
            .get(Coord3::new(x, y, z))
            .and_then(|tile| tile.prefabs.get(quad.index))
            .is_some_and(|prefab| is_comment(config, &prefab.path))
    };
    if !quads.iter().any(comment) {
        return None;
    }
    Some(
        quads
            .iter()
            .filter(|quad| !comment(quad))
            .copied()
            .collect(),
    )
}

fn string_var(env: &Environment, prefab: &Prefab, name: &str) -> String {
    let value = env.instance_var(prefab, name).constant();
    unescape(value.and_then(Constant::as_str).unwrap_or_default())
}

fn text_size(env: &Environment, prefab: &Prefab, name: &str) -> f32 {
    let value = env.instance_var(prefab, name).constant();
    let size = value.and_then(Constant::to_float);
    size.filter(|&size| size > 0.0)
        .unwrap_or(DEFAULT_SIZE)
        .min(MAX_SIZE)
}

/// A DM string as written in code (the parser keeps its escapes) as it reads: `\n` breaks the
/// line, taking a space after it along, and `\improper` and `\proper` vanish. Escapes it doesn't
/// know stay as written.
pub fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let word = ["improper", "proper"]
            .into_iter()
            .find_map(|word| rest.strip_prefix(word));
        if let Some(after) = word {
            rest = after.strip_prefix(' ').unwrap_or(after);
            continue;
        }
        let mut chars = rest.chars();
        match chars.next() {
            Some('n') => {
                out.push('\n');
                rest = chars.as_str();
                rest = rest.strip_prefix(' ').unwrap_or(rest);
                continue;
            }
            Some('t') => out.push_str("    "),
            Some(c @ ('"' | '\'' | '\\' | '[' | ']')) => out.push(c),
            // Not one we know: the backslash stays, and what follows is read as usual.
            _ => {
                out.push('\\');
                continue;
            }
        }
        rest = chars.as_str();
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_read_as_in_game() {
        assert_eq!(
            unescape(r"One.\n This is two.\nThree.\n\nFive."),
            "One.\nThis is two.\nThree.\n\nFive."
        );
        assert_eq!(unescape(r#"a \"b\" \[c\] \\n"#), r#"a "b" [c] \n"#);
        assert_eq!(unescape(r"\improper The Bar"), "The Bar");
        assert_eq!(unescape(r"odd \q and \"), r"odd \q and \");
    }
}
