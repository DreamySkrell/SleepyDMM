//! A selection of tiles, as made by the Select tool and by pasting.
//!
//! It is a set of tiles rather than a rectangle (see DESIGN.md), all on one z-level. The Select
//! tool only makes rectangles for now, and a paste that runs off the map edge is clipped.

use std::collections::BTreeSet;

use sleepydmm_map::Coord3;

/// Selected tiles, all on one z-level.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    tiles: BTreeSet<Coord3>,
}

/// Which sides of a selected tile lie on the selection's border.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Border {
    pub north: bool,
    pub south: bool,
    pub east: bool,
    pub west: bool,
}

impl Selection {
    pub fn new() -> Selection {
        Selection::default()
    }

    /// The tiles of the rectangle with corners `a` and `b`, on `a`'s z-level.
    pub fn rect(a: Coord3, b: Coord3) -> Selection {
        let mut tiles = BTreeSet::new();
        for y in a.y.min(b.y)..=a.y.max(b.y) {
            for x in a.x.min(b.x)..=a.x.max(b.x) {
                tiles.insert(Coord3::new(x, y, a.z));
            }
        }
        Selection { tiles }
    }

    /// These tiles. All should be on one z-level.
    pub fn from_tiles(tiles: impl IntoIterator<Item = Coord3>) -> Selection {
        Selection {
            tiles: tiles.into_iter().collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }

    pub fn len(&self) -> usize {
        self.tiles.len()
    }

    pub fn contains(&self, coord: Coord3) -> bool {
        self.tiles.contains(&coord)
    }

    /// The tiles, ordered by x, then y.
    pub fn tiles(&self) -> impl Iterator<Item = Coord3> + '_ {
        self.tiles.iter().copied()
    }

    /// The z-level of the selection, `None` if it is empty.
    pub fn z(&self) -> Option<i32> {
        self.tiles.first().map(|c| c.z)
    }

    /// The selection moved by `(dx, dy)`.
    pub fn translated(&self, dx: i32, dy: i32) -> Selection {
        Selection::from_tiles(self.tiles().map(|c| Coord3::new(c.x + dx, c.y + dy, c.z)))
    }

    /// The selection as runs of tiles along rows: `(y, first x, last x)`. Few shapes to draw
    /// even for a selection of a whole map.
    pub fn runs(&self) -> Vec<(i32, i32, i32)> {
        let mut rows: Vec<(i32, i32)> = self.tiles().map(|c| (c.y, c.x)).collect();
        rows.sort_unstable();
        let mut runs: Vec<(i32, i32, i32)> = Vec::new();
        for (y, x) in rows {
            match runs.last_mut() {
                Some((ry, _, last)) if *ry == y && *last + 1 == x => *last = x,
                _ => runs.push((y, x, x)),
            }
        }
        runs
    }

    /// The selected tiles with a side on the selection's border, and which sides those are.
    pub fn border(&self) -> Vec<(Coord3, Border)> {
        let out = |x, y, z| !self.tiles.contains(&Coord3::new(x, y, z));
        self.tiles()
            .filter_map(|c| {
                let border = Border {
                    north: out(c.x, c.y + 1, c.z),
                    south: out(c.x, c.y - 1, c.z),
                    east: out(c.x + 1, c.y, c.z),
                    west: out(c.x - 1, c.y, c.z),
                };
                (border != Border::default()).then_some((c, border))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_takes_corners_in_any_order() {
        let a = Selection::rect(Coord3::new(3, 1, 2), Coord3::new(1, 2, 2));
        assert_eq!(a.len(), 6);
        assert!(a.contains(Coord3::new(2, 2, 2)));
        assert!(!a.contains(Coord3::new(2, 2, 1)));
        assert_eq!(a.z(), Some(2));
        assert_eq!(Selection::new().z(), None);
    }

    #[test]
    fn runs_merge_rows() {
        let mut tiles: Vec<Coord3> = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(3, 2, 1))
            .tiles()
            .collect();
        tiles.push(Coord3::new(5, 1, 1));
        let selection = Selection::from_tiles(tiles);
        assert_eq!(selection.runs(), [(1, 1, 3), (1, 5, 5), (2, 1, 3)]);
    }

    #[test]
    fn border_of_a_rectangle() {
        let selection = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(3, 3, 1));
        let border = selection.border();
        // Every tile but the middle one.
        assert_eq!(border.len(), 8);
        let corner = border
            .iter()
            .find(|(c, _)| *c == Coord3::new(1, 3, 1))
            .unwrap()
            .1;
        assert_eq!(
            corner,
            Border {
                north: true,
                south: false,
                east: false,
                west: true
            }
        );
    }

    #[test]
    fn translated_moves_every_tile() {
        let selection = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(2, 1, 1));
        let moved = selection.translated(2, 3);
        assert_eq!(
            moved.tiles().collect::<Vec<_>>(),
            [Coord3::new(3, 4, 1), Coord3::new(4, 4, 1)]
        );
    }
}
