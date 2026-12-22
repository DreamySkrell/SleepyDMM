//! Copy, cut, paste and delete of tiles, as StrongDMM's (`dmmclip/dmmclip.go`,
//! `editor/tile.go`).
//!
//! Copy takes the visible atoms of each tile and remembers what was visible. Paste puts them at a
//! tile, the copied block's bottom-left there; on each tile it replaces the atoms of the types that
//! were visible when copying and keeps the rest. Delete removes the visible atoms.
//!
//! Copied tiles also have a text form ([`Clipboard::to_text`], [`Clipboard::from_text`]), for the
//! system clipboard, so people can send each other tiles over chat.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use sleepydmm_map::{
    AtomKind, Coord3, GridMap, Prefab, Transaction, atom_kind, format_prefab, parse_prefabs,
};

use crate::tile_edit::{TileDefaults, clear_visible, replace_visible, visible_atoms};
use crate::view::Visibility;

/// Copied tiles. One clipboard is shared by every open map.
#[derive(Debug, Clone)]
pub struct Clipboard {
    /// Offset of each tile from the anchor (the bottom-left one), and its visible atoms.
    tiles: Vec<(i32, i32, Vec<Prefab>)>,
    /// What was visible when copying.
    visibility: Visibility,
}

/// Text that holds tiles, but damaged.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum TextError {
    #[error("the tile at ({0},{1}) can't be read")]
    BadTile(i16, i16),
    #[error("there are two tiles at ({0},{1})")]
    SameTile(i16, i16),
}

/// Starts the line of the text form that lists what was hidden when copying.
const HIDDEN: &str = "hidden: ";
/// Marks a type on that line as shown, though a parent of it is hidden.
const SHOWN: &str = "not ";

/// What a paste does.
#[derive(Debug, Clone)]
pub struct Paste {
    pub transaction: Transaction,
    /// The tiles pasted on (those inside the map).
    pub tiles: Vec<Coord3>,
    /// What those tiles held before.
    pub under: HashMap<Coord3, Vec<Prefab>>,
}

impl Clipboard {
    /// Copies the visible atoms of these tiles. `None` if none of them is on the map.
    pub fn copy(map: &GridMap, tiles: &[Coord3], visibility: &Visibility) -> Option<Clipboard> {
        let mut copied: Vec<(Coord3, Vec<Prefab>)> = tiles
            .iter()
            .filter_map(|&c| {
                let tile = map.grid().get(c)?;
                Some((c, visible_atoms(&tile.prefabs, visibility)))
            })
            .collect();
        // StrongDMM sorts by x, then y, and anchors on the first: the bottom-left tile of a
        // rectangle.
        copied.sort_by_key(|(c, _)| (c.x, c.y));
        let anchor = copied.first()?.0;
        Some(Clipboard {
            tiles: copied
                .into_iter()
                .map(|(c, prefabs)| (c.x - anchor.x, c.y - anchor.y, prefabs))
                .collect(),
            visibility: visibility.clone(),
        })
    }

    /// Number of tiles copied.
    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    /// Pastes with the anchor at `at`. Tiles that would fall outside the map are left out.
    pub fn paste(&self, map: &GridMap, at: Coord3, defaults: &TileDefaults) -> Paste {
        let mut paste = Paste {
            transaction: Transaction::new(),
            tiles: Vec::new(),
            under: HashMap::new(),
        };
        for (dx, dy, prefabs) in &self.tiles {
            let coord = Coord3::new(at.x + dx, at.y + dy, at.z);
            let Some(tile) = map.grid().get(coord) else {
                continue;
            };
            let new = replace_visible(&tile.prefabs, prefabs, &self.visibility, defaults);
            paste.transaction.set_tile(coord, new);
            paste.tiles.push(coord);
            paste.under.insert(coord, tile.prefabs.clone());
        }
        paste
    }

    /// The copied tiles as text, for the system clipboard: one line per tile, its offset from the
    /// bottom-left tile and its atoms as a map writes them. If types were hidden, a line before
    /// them says which.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        if !self.visibility.shows_all() {
            let rules: Vec<String> = (self.visibility.rules())
                .map(|(path, hidden)| format!("{}{path}", if hidden { "" } else { SHOWN }))
                .collect();
            let _ = writeln!(text, "{HIDDEN}{}", rules.join(", "));
        }
        for (dx, dy, prefabs) in &self.tiles {
            let atoms: Vec<String> = prefabs.iter().map(format_prefab).collect();
            let _ = writeln!(text, "({dx},{dy}) = ({})", atoms.join(","));
        }
        text
    }

    /// Reads tiles from their text form. Other lines around them (the rest of a chat message, a
    /// code block's backticks) are skipped; `None` if there are no tiles.
    pub fn from_text(text: &str) -> Result<Option<Clipboard>, TextError> {
        let mut tiles = Vec::new();
        let mut seen = HashSet::new();
        let mut hidden = None;
        // Most tiles of a big copy are alike.
        let mut parsed: HashMap<&str, Vec<Prefab>> = HashMap::new();
        for line in text.lines() {
            let line = line.trim().trim_matches('`').trim();
            if let Some(rules) = line.strip_prefix(HIDDEN) {
                hidden = hidden.or_else(|| parse_hidden(rules));
                continue;
            }
            let Some((x, y, atoms)) = split_tile(line) else {
                continue;
            };
            let bad = TextError::BadTile(x, y);
            let atoms = atoms.strip_suffix(')').ok_or(bad.clone())?;
            let prefabs = match parsed.get(atoms) {
                Some(prefabs) => prefabs.clone(),
                None => {
                    let prefabs = parse_prefabs(atoms).map_err(|_| bad.clone())?;
                    if !prefabs.iter().all(|p| is_atom(&p.path)) {
                        return Err(bad);
                    }
                    parsed.insert(atoms, prefabs.clone());
                    prefabs
                }
            };
            if !seen.insert((x, y)) {
                return Err(TextError::SameTile(x, y));
            }
            tiles.push((i32::from(x), i32::from(y), prefabs));
        }
        if tiles.is_empty() {
            return Ok(None);
        }
        // Without the line (older versions wrote none), no turfs or no areas at all means they
        // were hidden, as every tile has both: pasting must not reset them.
        let visibility = hidden.unwrap_or_else(|| {
            let mut visibility = Visibility::new();
            for (kind, path) in [(AtomKind::Turf, "/turf"), (AtomKind::Area, "/area")] {
                let mut atoms = tiles.iter().flat_map(|(_, _, prefabs)| prefabs);
                if !atoms.any(|p| atom_kind(&p.path) == kind) {
                    visibility.set_hidden(path, true);
                }
            }
            visibility
        });
        Ok(Some(Clipboard { tiles, visibility }))
    }
}

/// Removes the visible atoms of these tiles (those on the map).
pub fn delete_tiles(
    map: &GridMap,
    tiles: &[Coord3],
    visibility: &Visibility,
    defaults: &TileDefaults,
) -> Transaction {
    let mut tx = Transaction::new();
    for &coord in tiles {
        if let Some(tile) = map.grid().get(coord) {
            tx.set_tile(coord, clear_visible(&tile.prefabs, visibility, defaults));
        }
    }
    tx
}

/// Splits `(x,y) = (atoms)` into the offset and `atoms)`. `None` if the line isn't a tile.
fn split_tile(line: &str) -> Option<(i16, i16, &str)> {
    let (offset, atoms) = line.strip_prefix('(')?.split_once(") = (")?;
    let (x, y) = offset.split_once(',')?;
    Some((x.parse().ok()?, y.parse().ok()?, atoms))
}

/// Reads the types of the "hidden" line. `None` if it holds anything else.
fn parse_hidden(rules: &str) -> Option<Visibility> {
    let mut visibility = Visibility::new();
    for rule in rules.split(',').map(str::trim) {
        let (path, hidden) = match rule.strip_prefix(SHOWN) {
            Some(path) => (path, false),
            None => (rule, true),
        };
        if !is_atom(path) {
            return None;
        }
        visibility.set_hidden(path, hidden);
    }
    Some(visibility)
}

/// True for the path of a type that can be on a map.
fn is_atom(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some("")
        && matches!(parts.next(), Some("area" | "turf" | "obj" | "mob"))
        && parts.all(|part| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;
    use sleepydmm_map::Constant;

    fn prefabs(paths: &[&str]) -> Vec<Prefab> {
        paths.iter().map(|&p| Prefab::from_path(p)).collect()
    }

    fn defaults() -> TileDefaults {
        TileDefaults {
            turf: Prefab::from_path("/turf/space"),
            area: Prefab::from_path("/area/space"),
        }
    }

    /// A 4×4 map; tile (1,1) has a lamp and (2,1) a mob.
    fn doc() -> Document {
        let mut doc = Document::new(GridMap::new(
            Coord3::new(4, 4, 1),
            prefabs(&["/turf/floor", "/area/hall"]),
        ));
        let mut tx = Transaction::new();
        tx.set_tile(
            Coord3::new(1, 1, 1),
            prefabs(&["/obj/lamp", "/turf/wall", "/area/hall"]),
        );
        tx.set_tile(
            Coord3::new(2, 1, 1),
            prefabs(&["/mob/cat", "/turf/floor", "/area/hall"]),
        );
        doc.apply("setup", tx).unwrap();
        doc
    }

    fn paths_at(doc: &Document, x: i32, y: i32) -> Vec<String> {
        let tile = doc.map().grid().get(Coord3::new(x, y, 1)).unwrap();
        tile.prefabs.iter().map(|p| p.path.clone()).collect()
    }

    #[test]
    fn copy_anchors_on_the_bottom_left_tile() {
        let doc = doc();
        let tiles = [
            Coord3::new(2, 2, 1),
            Coord3::new(1, 1, 1),
            Coord3::new(2, 1, 1),
            Coord3::new(1, 2, 1),
            Coord3::new(9, 9, 1),
        ];
        let clip = Clipboard::copy(doc.map(), &tiles, &Visibility::new()).unwrap();
        assert_eq!(clip.len(), 4, "tiles off the map are left out");
        assert_eq!(clip.tiles[0].0, 0);
        assert_eq!(clip.tiles[0].1, 0);
        assert_eq!(
            clip.tiles[0].2,
            prefabs(&["/obj/lamp", "/turf/wall", "/area/hall"])
        );
        assert!(Clipboard::copy(doc.map(), &[], &Visibility::new()).is_none());
    }

    #[test]
    fn paste_replaces_what_was_visible_and_undo_restores() {
        let mut doc = doc();
        let mut visibility = Visibility::new();
        visibility.set_hidden("/area", true);
        let clip = Clipboard::copy(
            doc.map(),
            &[Coord3::new(1, 1, 1), Coord3::new(2, 1, 1)],
            &visibility,
        )
        .unwrap();
        // Areas were hidden: they are neither copied nor replaced.
        assert_eq!(clip.tiles[0].2, prefabs(&["/obj/lamp", "/turf/wall"]));

        let before = doc.map().clone();
        let mut tx = Transaction::new();
        tx.set_tile(
            Coord3::new(3, 3, 1),
            prefabs(&["/obj/x", "/turf/floor", "/area/o"]),
        );
        doc.apply("setup", tx).unwrap();
        let before_paste = doc.map().clone();
        // Pasted at (3,3): its obj and turf go, its area stays. (4,3) gets the mob.
        let paste = clip.paste(doc.map(), Coord3::new(3, 3, 1), &defaults());
        assert_eq!(paste.tiles, [Coord3::new(3, 3, 1), Coord3::new(4, 3, 1)]);
        assert_eq!(
            paste.under[&Coord3::new(3, 3, 1)],
            prefabs(&["/obj/x", "/turf/floor", "/area/o"])
        );
        doc.apply("Paste", paste.transaction).unwrap();
        assert_eq!(paths_at(&doc, 3, 3), ["/obj/lamp", "/turf/wall", "/area/o"]);
        assert_eq!(
            paths_at(&doc, 4, 3),
            ["/mob/cat", "/turf/floor", "/area/hall"]
        );

        doc.undo();
        assert_eq!(doc.map().grid(), before_paste.grid());
        doc.undo();
        assert_eq!(doc.map().grid(), before.grid());
    }

    #[test]
    fn paste_off_the_edge_is_clipped() {
        let doc = doc();
        let clip = Clipboard::copy(
            doc.map(),
            &[Coord3::new(1, 1, 1), Coord3::new(2, 1, 1)],
            &Visibility::new(),
        )
        .unwrap();
        let paste = clip.paste(doc.map(), Coord3::new(4, 4, 1), &defaults());
        assert_eq!(paste.tiles, [Coord3::new(4, 4, 1)]);
        assert_eq!(paste.transaction.len(), 1);
    }

    #[test]
    fn delete_keeps_hidden_atoms_and_restores_defaults() {
        let mut doc = doc();
        let before = doc.map().clone();
        let mut visibility = Visibility::new();
        visibility.set_hidden("/mob", true);
        let tx = delete_tiles(
            doc.map(),
            &[Coord3::new(1, 1, 1), Coord3::new(2, 1, 1)],
            &visibility,
            &defaults(),
        );
        doc.apply("Delete", tx).unwrap();
        assert_eq!(paths_at(&doc, 1, 1), ["/turf/space", "/area/space"]);
        assert_eq!(
            paths_at(&doc, 2, 1),
            ["/mob/cat", "/turf/space", "/area/space"]
        );
        doc.undo();
        assert_eq!(doc.map().grid(), before.grid());
    }

    #[test]
    fn text_form() {
        let mut doc = doc();
        let mut lamp = prefabs(&["/obj/lamp", "/turf/wall"]);
        lamp[0].vars.insert("name".into(), Constant::string("lamp"));
        lamp[0].vars.insert("dir".into(), Constant::Float(4.0));
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), lamp);
        doc.apply("x", tx).unwrap();
        let clip = Clipboard::copy(
            doc.map(),
            &[Coord3::new(1, 1, 1), Coord3::new(1, 2, 1)],
            &Visibility::new(),
        )
        .unwrap();
        assert_eq!(
            clip.to_text(),
            "(0,0) = (/obj/lamp{name = \"lamp\"; dir = 4},/turf/wall)\n\
             (0,1) = (/turf/floor,/area/hall)\n"
        );
    }

    #[test]
    fn text_is_read_back() {
        let mut doc = doc();
        let mut lamp = prefabs(&["/obj/lamp", "/turf/wall", "/area/hall"]);
        lamp[0]
            .vars
            .insert("name".into(), Constant::string(r#"a \"b\"; (c), {d}"#));
        let mut tx = Transaction::new();
        tx.set_tile(Coord3::new(1, 1, 1), lamp);
        doc.apply("x", tx).unwrap();
        let mut visibility = Visibility::new();
        // An L shape, whose bottom-left tile has one below and right of it.
        let tiles = [
            Coord3::new(1, 2, 1),
            Coord3::new(2, 1, 1),
            Coord3::new(1, 3, 1),
        ];
        for hide in [None, Some("/area"), Some("/mob"), Some("/turf")] {
            if let Some(path) = hide {
                visibility.set_hidden(path, true);
                visibility.set_hidden("/mob/cat", false);
            }
            for tiles in [&tiles[..], &[Coord3::new(1, 1, 1)]] {
                let clip = Clipboard::copy(doc.map(), tiles, &visibility).unwrap();
                let read = Clipboard::from_text(&clip.to_text()).unwrap().unwrap();
                assert_eq!(read.tiles, clip.tiles);
                assert!(read.visibility.rules().eq(visibility.rules()));
            }
        }
    }

    #[test]
    fn pasting_text_is_as_pasting_the_copy_and_undo_restores() {
        let mut doc = doc();
        let before = doc.map().clone();
        let mut visibility = Visibility::new();
        visibility.set_hidden("/area", true);
        let clip = Clipboard::copy(doc.map(), &[Coord3::new(1, 1, 1)], &visibility).unwrap();
        let read = Clipboard::from_text(&clip.to_text()).unwrap().unwrap();
        let paste = read.paste(doc.map(), Coord3::new(3, 3, 1), &defaults());
        doc.apply("Paste", paste.transaction).unwrap();
        assert_eq!(
            paths_at(&doc, 3, 3),
            ["/obj/lamp", "/turf/wall", "/area/hall"]
        );
        doc.undo();
        assert_eq!(doc.map().grid(), before.grid());
    }

    #[test]
    fn tiles_are_found_in_a_chat_message() {
        let text = "Mapper - Today at 12:34\r\nlook (at this) = (nice)\r\n\
                    ```(0,0) = (/obj/lamp,/turf/wall)\r\n(1,-1) = ()```\r\nhidden: treasure\r\n";
        let clip = Clipboard::from_text(text).unwrap().unwrap();
        assert_eq!(
            clip.tiles,
            [
                (0, 0, prefabs(&["/obj/lamp", "/turf/wall"])),
                (1, -1, vec![])
            ]
        );
        // No areas and no word on what was hidden: areas are left alone.
        assert!(clip.visibility.is_hidden("/area/hall"));
        assert!(clip.visibility.is_visible("/turf/wall"));
    }

    #[test]
    fn other_text_has_no_tiles_and_damaged_tiles_are_an_error() {
        for text in [
            "",
            "hello",
            "/obj/lamp",
            "(1,2)",
            "x = (1,2)",
            "hidden: /area",
        ] {
            assert!(Clipboard::from_text(text).unwrap().is_none(), "{text}");
        }
        for text in [
            // Cut short.
            "(0,0) = (/obj/lamp,/turf/wall)\n(1,2) = (/obj/lamp{name = \"la",
            "(1,2) = (/obj/lamp,/turf",
            // Chat ate the backslashes.
            r#"(1,2) = (/obj/lamp{name = "a "b""},/turf/wall)"#,
            // Not types a map can hold.
            "(1,2) = (/datum/x)",
            "(1,2) = (5)",
        ] {
            assert_eq!(
                Clipboard::from_text(text).unwrap_err(),
                TextError::BadTile(1, 2),
                "{text}"
            );
        }
        assert_eq!(
            Clipboard::from_text("(0,0) = (/turf/a)\n(0,0) = (/turf/b)").unwrap_err(),
            TextError::SameTile(0, 0)
        );
    }
}
