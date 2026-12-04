//! Hiding single atoms rather than types: the search panel's "only found" and "hide found".

use std::collections::HashSet;

use sleepydmm_map::{AtomKind, Coord3, atom_kind};

/// Which atoms to hide, by place (tile and index in the tile), on top of the type filters.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum AtomFilter {
    /// Hides nothing.
    #[default]
    Off,
    /// Shows only these among objs and mobs; turfs and areas are left to the type filters.
    Only(HashSet<(Coord3, usize)>),
    /// Hides these.
    Hide(HashSet<(Coord3, usize)>),
}

impl AtomFilter {
    /// True if the atom of type `path` at `index` on the tile at `coord` is hidden.
    pub fn hides(&self, coord: Coord3, index: usize, path: &str) -> bool {
        match self {
            AtomFilter::Off => false,
            AtomFilter::Only(shown) => {
                atom_kind(path) == AtomKind::Movable && !shown.contains(&(coord, index))
            }
            AtomFilter::Hide(hidden) => hidden.contains(&(coord, index)),
        }
    }

    /// The tiles whose atoms are shown differently under `self` and `other`, or `None` if that
    /// may be any tile (the mode changed, or `Only` is on or off).
    pub fn changed_tiles(&self, other: &AtomFilter) -> Option<HashSet<Coord3>> {
        let (a, b) = match (self, other) {
            (AtomFilter::Off, AtomFilter::Off) => return Some(HashSet::new()),
            (AtomFilter::Only(a), AtomFilter::Only(b))
            | (AtomFilter::Hide(a), AtomFilter::Hide(b)) => (a, b),
            (AtomFilter::Off, AtomFilter::Hide(set)) | (AtomFilter::Hide(set), AtomFilter::Off) => {
                return Some(set.iter().map(|&(c, _)| c).collect());
            }
            _ => return None,
        };
        Some(a.symmetric_difference(b).map(|&(c, _)| c).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(places: &[(i32, usize)]) -> HashSet<(Coord3, usize)> {
        places
            .iter()
            .map(|&(x, i)| (Coord3::new(x, 1, 1), i))
            .collect()
    }

    #[test]
    fn only_hides_other_movables() {
        let filter = AtomFilter::Only(set(&[(1, 0)]));
        let c = Coord3::new(1, 1, 1);
        assert!(!filter.hides(c, 0, "/obj/lamp"));
        assert!(filter.hides(c, 1, "/obj/lamp"));
        assert!(filter.hides(c, 1, "/mob/cat"));
        assert!(!filter.hides(c, 2, "/turf/floor"));
        assert!(!filter.hides(c, 3, "/area/hall"));
    }

    #[test]
    fn hide_hides_just_those() {
        let filter = AtomFilter::Hide(set(&[(1, 2)]));
        let c = Coord3::new(1, 1, 1);
        assert!(filter.hides(c, 2, "/turf/floor"));
        assert!(!filter.hides(c, 0, "/obj/lamp"));
        assert!(!AtomFilter::Off.hides(c, 0, "/obj/lamp"));
    }

    #[test]
    fn changed_tiles() {
        let a = AtomFilter::Hide(set(&[(1, 0), (2, 0)]));
        let b = AtomFilter::Hide(set(&[(1, 0), (3, 1)]));
        let changed = a.changed_tiles(&b).unwrap();
        assert_eq!(changed.len(), 2);
        assert!(changed.contains(&Coord3::new(2, 1, 1)));
        assert_eq!(AtomFilter::Off.changed_tiles(&a).unwrap().len(), 2);
        assert!(
            AtomFilter::Off
                .changed_tiles(&AtomFilter::Off)
                .unwrap()
                .is_empty()
        );
        assert!(a.changed_tiles(&AtomFilter::Only(set(&[]))).is_none());
        assert!(
            AtomFilter::Off
                .changed_tiles(&AtomFilter::Only(set(&[])))
                .is_none()
        );
    }
}
