//! A selection of tiles, as made by the Select tool and by pasting.
//!
//! It is a set of tiles rather than a rectangle (see DESIGN.md), all on one z-level. The Select
//! tool makes rectangles, adds them to the selection or takes them out of it; a paste that runs
//! off the map edge is clipped; [`select_room`] and [`select_area`] flood-fill from a tile.

use std::collections::BTreeSet;

use sleepydmm_env::SelectRoom;
use sleepydmm_map::{AtomKind, Coord3, GridMap, Prefab, TypeFilter, atom_kind};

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

    /// Adds `other`'s tiles. A selection on another z-level is replaced instead, since a
    /// selection is on one z-level.
    pub fn add(&mut self, other: &Selection) {
        if self.z().is_some_and(|z| other.z().is_some_and(|o| o != z)) {
            self.tiles.clear();
        }
        self.tiles.extend(other.tiles());
    }

    /// The tiles in both.
    pub fn intersection(&self, other: &Selection) -> Selection {
        Selection {
            tiles: self.tiles.intersection(&other.tiles).copied().collect(),
        }
    }

    /// Takes `other`'s tiles out.
    pub fn remove(&mut self, other: &Selection) {
        self.tiles.retain(|c| !other.contains(*c));
    }

    /// The selection plus one ring of tiles around it (diagonals included), inside a map of
    /// `size`: a room with its walls.
    pub fn with_ring(&self, size: Coord3) -> Selection {
        let mut tiles = self.tiles.clone();
        for c in self.tiles() {
            for dy in -1..=1 {
                for dx in -1..=1 {
                    let (x, y) = (c.x + dx, c.y + dy);
                    if (1..=size.x).contains(&x) && (1..=size.y).contains(&y) {
                        tiles.insert(Coord3::new(x, y, c.z));
                    }
                }
            }
        }
        Selection { tiles }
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

    /// The tiles of a `width`×`height` map outside the selection, as runs along rows like
    /// [`runs`](Self::runs): what a focus dims.
    pub fn outside_runs(&self, width: i32, height: i32) -> Vec<(i32, i32, i32)> {
        let inside = self.runs();
        let mut runs = Vec::new();
        let mut next = inside.iter().peekable();
        for y in 1..=height {
            let mut x = 1;
            while let Some(&&(ry, x0, x1)) = next.peek() {
                if ry > y {
                    break;
                }
                next.next();
                if ry < y {
                    continue;
                }
                if x0 > x {
                    runs.push((y, x, (x0 - 1).min(width)));
                }
                x = x.max(x1 + 1);
            }
            if x <= width {
                runs.push((y, x, width));
            }
        }
        runs.retain(|&(_, x0, x1)| x0 <= x1);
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

/// What bounds a room for [`select_room`]: tiles holding a `stop` type (with subtypes) that is
/// not an `except` type (with subtypes). From the codebase config's `[select_room]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RoomBounds {
    stop: Vec<TypeFilter>,
    except: Vec<TypeFilter>,
}

impl RoomBounds {
    pub fn new(config: &SelectRoom) -> RoomBounds {
        let filters = |paths: &[String]| paths.iter().map(TypeFilter::with_subtypes).collect();
        RoomBounds {
            stop: filters(&config.stop),
            except: filters(&config.except),
        }
    }

    pub fn is_boundary(&self, prefab: &Prefab) -> bool {
        self.stop.iter().any(|f| f.matches(&prefab.path))
            && !self.except.iter().any(|f| f.matches(&prefab.path))
    }

    /// True if the tile holds a boundary atom (hidden or not).
    pub fn bounds_tile(&self, prefabs: &[Prefab]) -> bool {
        prefabs.iter().any(|p| self.is_boundary(p))
    }
}

/// The room around `start`: the tiles reached from it going north, south, east and west without
/// crossing a boundary tile, on its z-level. Empty if `start` is outside the map or a boundary.
pub fn select_room(map: &GridMap, start: Coord3, bounds: &RoomBounds) -> Selection {
    flood(map, start, |_, prefabs| !bounds.bounds_tile(prefabs))
}

/// The tiles of `start`'s area reached from it going north, south, east and west: those with the
/// same area (the same area prefab). Empty if `start` is outside the map or has no area.
pub fn select_area(map: &GridMap, start: Coord3) -> Selection {
    let Some(area) = map.grid().get(start).and_then(|t| area_of(&t.prefabs)) else {
        return Selection::new();
    };
    let area = area.clone();
    flood(map, start, |_, prefabs| area_of(prefabs) == Some(&area))
}

/// What the Flood Fill tool matches tiles by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FloodBy {
    /// The same turfs (the same turf prefabs, in the same order).
    Turf,
    /// The same area prefab.
    Area,
}

/// The tiles reached from `start` going north, south, east and west through tiles with the same
/// turfs or area as it (`by`), each one `within` the bounds (the selection, the focus). Empty if
/// `start` is outside the map or the bounds, or (by area) has no area.
pub fn flood_region(
    map: &GridMap,
    start: Coord3,
    by: FloodBy,
    within: impl Fn(Coord3) -> bool,
) -> Selection {
    let Some(tile) = map.grid().get(start) else {
        return Selection::new();
    };
    match by {
        FloodBy::Turf => {
            let turfs: Vec<Prefab> = turfs_of(&tile.prefabs).cloned().collect();
            flood(map, start, |c, prefabs| {
                within(c) && turfs_of(prefabs).eq(turfs.iter())
            })
        }
        FloodBy::Area => {
            let Some(area) = area_of(&tile.prefabs).cloned() else {
                return Selection::new();
            };
            flood(map, start, |c, prefabs| {
                within(c) && area_of(prefabs) == Some(&area)
            })
        }
    }
}

/// The turfs of a tile, bottom first.
fn turfs_of(prefabs: &[Prefab]) -> impl Iterator<Item = &Prefab> {
    prefabs
        .iter()
        .filter(|p| atom_kind(&p.path) == AtomKind::Turf)
}

/// The area of a tile: its last area prefab, as BYOND puts a tile in one area.
pub fn area_of(prefabs: &[Prefab]) -> Option<&Prefab> {
    prefabs
        .iter()
        .rev()
        .find(|p| atom_kind(&p.path) == AtomKind::Area)
}

/// The tiles reached from `start` (included if `inside` it) through tiles that are `inside`.
fn flood(map: &GridMap, start: Coord3, inside: impl Fn(Coord3, &[Prefab]) -> bool) -> Selection {
    let grid = map.grid();
    let mut tiles = BTreeSet::new();
    let mut todo = vec![start];
    while let Some(c) = todo.pop() {
        if tiles.contains(&c) {
            continue;
        }
        match grid.get(c) {
            Some(tile) if inside(c, &tile.prefabs) => {}
            _ => continue,
        }
        tiles.insert(c);
        for (dx, dy) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            todo.push(Coord3::new(c.x + dx, c.y + dy, c.z));
        }
    }
    Selection { tiles }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map drawn as text, top row first: `#` wall, `d` door, `f` firedoor, `.` floor; `A`/`B`
    /// in `areas` give each tile's area.
    fn map(rows: &[&str], areas: &[&str]) -> GridMap {
        let height = rows.len() as i32;
        let width = rows[0].len() as i32;
        let mut map = GridMap::new(
            Coord3::new(width, height, 1),
            vec![Prefab::from_path("/turf/floor")],
        );
        let mut tx = sleepydmm_map::Transaction::new();
        for (row, (line, area_line)) in rows.iter().zip(areas).enumerate() {
            let y = height - row as i32;
            for (col, (ch, area)) in line.chars().zip(area_line.chars()).enumerate() {
                let mut prefabs = vec![Prefab::from_path(match ch {
                    '#' => "/turf/wall",
                    _ => "/turf/floor",
                })];
                match ch {
                    'd' => prefabs.insert(0, Prefab::from_path("/obj/door/airlock")),
                    'f' => prefabs.insert(0, Prefab::from_path("/obj/door/firedoor")),
                    _ => {}
                }
                prefabs.push(Prefab::from_path(format!(
                    "/area/{}",
                    area.to_ascii_lowercase()
                )));
                tx.set_tile(Coord3::new(col as i32 + 1, y, 1), prefabs);
            }
        }
        map.apply(tx).unwrap();
        map
    }

    fn bounds() -> RoomBounds {
        RoomBounds::new(&SelectRoom {
            stop: vec!["/turf/wall".to_owned(), "/obj/door".to_owned()],
            except: vec!["/obj/door/firedoor".to_owned()],
        })
    }

    fn xy(selection: &Selection) -> Vec<(i32, i32)> {
        let mut tiles: Vec<_> = selection.tiles().map(|c| (c.x, c.y)).collect();
        tiles.sort_by_key(|&(x, y)| (std::cmp::Reverse(y), x));
        tiles
    }

    #[test]
    fn room_stops_at_walls_and_doors_but_not_firedoors() {
        let rows = [
            "#######", //
            "#..#..#", //
            "#..d.f#", //
            "#######",
        ];
        let areas = ["AAAAAAA"; 4];
        let map = map(&rows, &areas);
        let left = select_room(&map, Coord3::new(2, 3, 1), &bounds());
        assert_eq!(xy(&left), [(2, 3), (3, 3), (2, 2), (3, 2)]);
        // The firedoor tile is part of the room on the right.
        let right = select_room(&map, Coord3::new(5, 3, 1), &bounds());
        assert_eq!(xy(&right), [(5, 3), (6, 3), (5, 2), (6, 2)]);
        // A wall or door is no room.
        assert!(select_room(&map, Coord3::new(1, 1, 1), &bounds()).is_empty());
        assert!(select_room(&map, Coord3::new(4, 2, 1), &bounds()).is_empty());
        assert!(select_room(&map, Coord3::new(9, 9, 1), &bounds()).is_empty());
        // No bounds: the whole map.
        let all = select_room(&map, Coord3::new(2, 2, 1), &RoomBounds::default());
        assert_eq!(all.len(), 28);
    }

    #[test]
    fn area_fills_connected_tiles_of_the_same_area() {
        let rows = ["....", "....", "...."];
        let areas = ["AABA", "AABA", "BBBA"];
        let map = map(&rows, &areas);
        let a = select_area(&map, Coord3::new(1, 3, 1));
        assert_eq!(xy(&a), [(1, 3), (2, 3), (1, 2), (2, 2)]);
        let b = select_area(&map, Coord3::new(3, 3, 1));
        assert_eq!(b.len(), 5);
        // Same area, not connected: the right column is apart from the top-left block.
        assert!(!a.contains(Coord3::new(4, 3, 1)));
    }

    #[test]
    fn flood_region_matches_turfs_or_areas_within_bounds() {
        let rows = [
            "..#.", //
            "..#.", //
            "....",
        ];
        let areas = ["AABB", "AABB", "AAAB"];
        let map = map(&rows, &areas);
        let all = |_| true;
        // Floor: every floor tile, around the wall.
        let floor = flood_region(&map, Coord3::new(1, 3, 1), FloodBy::Turf, all);
        assert_eq!(floor.len(), 10);
        // The airlock doesn't matter, only the turfs do; areas don't stop it either.
        let wall = flood_region(&map, Coord3::new(3, 3, 1), FloodBy::Turf, all);
        assert_eq!(xy(&wall), [(3, 3), (3, 2)]);
        let b = flood_region(&map, Coord3::new(4, 1, 1), FloodBy::Area, all);
        assert_eq!(xy(&b), [(3, 3), (4, 3), (3, 2), (4, 2), (4, 1)]);
        // Bounds: the bottom row only.
        let bottom = |c: Coord3| c.y == 1;
        let row = flood_region(&map, Coord3::new(1, 1, 1), FloodBy::Turf, bottom);
        assert_eq!(xy(&row), [(1, 1), (2, 1), (3, 1), (4, 1)]);
        assert!(flood_region(&map, Coord3::new(1, 3, 1), FloodBy::Turf, bottom).is_empty());
        assert!(flood_region(&map, Coord3::new(9, 9, 1), FloodBy::Turf, all).is_empty());
    }

    #[test]
    fn ring_adds_walls_around_inside_the_map() {
        let room = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(2, 2, 1));
        let ringed = room.with_ring(Coord3::new(5, 5, 1));
        // 4x4 minus what falls off the map at x=0 and y=0: 3x3.
        assert_eq!(ringed.len(), 9);
        assert!(ringed.contains(Coord3::new(3, 3, 1)));
    }

    #[test]
    fn outside_runs_fill_the_gaps() {
        let mut tiles: Vec<Coord3> = Selection::rect(Coord3::new(2, 2, 1), Coord3::new(3, 2, 1))
            .tiles()
            .collect();
        tiles.push(Coord3::new(5, 2, 1));
        let selection = Selection::from_tiles(tiles);
        assert_eq!(
            selection.outside_runs(5, 3),
            [(1, 1, 5), (2, 1, 1), (2, 4, 4), (3, 1, 5)]
        );
        assert_eq!(Selection::new().outside_runs(2, 1), [(1, 1, 2)]);
        let all = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(2, 2, 1));
        assert!(all.outside_runs(2, 2).is_empty());
    }

    #[test]
    fn add_and_remove() {
        let mut s = Selection::rect(Coord3::new(1, 1, 1), Coord3::new(2, 1, 1));
        s.add(&Selection::rect(Coord3::new(2, 1, 1), Coord3::new(3, 1, 1)));
        assert_eq!(s.len(), 3);
        s.remove(&Selection::rect(Coord3::new(1, 1, 1), Coord3::new(1, 1, 1)));
        assert_eq!(s.len(), 2);
        let both = s.intersection(&Selection::rect(Coord3::new(3, 1, 1), Coord3::new(5, 1, 1)));
        assert_eq!(both.tiles().collect::<Vec<_>>(), [Coord3::new(3, 1, 1)]);
        // Adding on another z-level starts over there.
        s.add(&Selection::rect(Coord3::new(1, 1, 2), Coord3::new(1, 1, 2)));
        assert_eq!(s.tiles().collect::<Vec<_>>(), [Coord3::new(1, 1, 2)]);
    }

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
