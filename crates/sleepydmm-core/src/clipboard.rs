//! Copy, cut, paste and delete of tiles, as StrongDMM's (`dmmclip/dmmclip.go`,
//! `editor/tile.go`).
//!
//! Copy takes the visible atoms of each tile and remembers what was visible. Paste puts them at a
//! tile, the copied block's bottom-left there; on each tile it replaces the atoms of the types that
//! were visible when copying and keeps the rest. Delete removes the visible atoms.

use std::collections::HashMap;
use std::fmt::Write;

use sleepydmm_map::{Coord3, GridMap, Prefab, Transaction, format_value};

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
    /// bottom-left tile and its atoms as a map writes them.
    pub fn to_text(&self) -> String {
        let mut text = String::new();
        for (dx, dy, prefabs) in &self.tiles {
            let atoms: Vec<String> = prefabs.iter().map(prefab_text).collect();
            let _ = writeln!(text, "({dx},{dy}) = ({})", atoms.join(","));
        }
        text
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

/// A prefab in a map's one-line form, `/path{name = value; ...}`.
fn prefab_text(prefab: &Prefab) -> String {
    if prefab.vars.is_empty() {
        return prefab.path.clone();
    }
    let vars: Vec<String> = prefab
        .vars
        .iter()
        .map(|(name, value)| format!("{name} = {}", format_value(value)))
        .collect();
    format!("{}{{{}}}", prefab.path, vars.join("; "))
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
}
