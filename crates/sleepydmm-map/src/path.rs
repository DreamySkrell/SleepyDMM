//! Type paths: which kind of atom a path is, subtype checks, and type filters.
//!
//! These work on path text alone, without loading the codebase.

/// The three groups of atoms on a tile, in the order maps list them: movables (objs and mobs) first,
/// then the turf, then the area. StrongDMM sorts tiles this way and mapmerge2 enforces it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AtomKind {
    Movable,
    Turf,
    Area,
}

/// Which group a prefab with this path belongs to. Anything not under `/turf` or `/area` counts as
/// a movable, as in StrongDMM.
pub fn atom_kind(path: &str) -> AtomKind {
    if is_subtype(path, "/area") {
        AtomKind::Area
    } else if is_subtype(path, "/turf") {
        AtomKind::Turf
    } else {
        AtomKind::Movable
    }
}

/// True if `path` is `parent` or a subtype of it, comparing whole path segments: `/obj/item/x` is a
/// subtype of `/obj/item`, but `/obj/itemx` is not.
pub fn is_subtype(path: &str, parent: &str) -> bool {
    let parent = parent.trim_end_matches('/');
    match path.strip_prefix(parent) {
        Some(rest) => rest.is_empty() || rest.starts_with('/'),
        None => false,
    }
}

/// Selects prefabs by type path: exactly that type, or also its subtypes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeFilter {
    pub path: String,
    pub subtypes: bool,
}

impl TypeFilter {
    pub fn exact(path: impl Into<String>) -> TypeFilter {
        TypeFilter {
            path: path.into(),
            subtypes: false,
        }
    }

    pub fn with_subtypes(path: impl Into<String>) -> TypeFilter {
        TypeFilter {
            path: path.into(),
            subtypes: true,
        }
    }

    pub fn matches(&self, path: &str) -> bool {
        if self.subtypes {
            is_subtype(path, &self.path)
        } else {
            path == self.path.trim_end_matches('/')
        }
    }

    /// The kind of atom every match is, if the filter can only match one kind.
    /// `None` for filters such as `/atom` or `/` that can match several kinds.
    pub fn kind(&self) -> Option<AtomKind> {
        let kind = atom_kind(&self.path);
        match kind {
            AtomKind::Movable if !self.subtypes => Some(kind),
            AtomKind::Movable
                if is_subtype(&self.path, "/obj") || is_subtype(&self.path, "/mob") =>
            {
                Some(kind)
            }
            AtomKind::Movable => None,
            _ => Some(kind),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtype_compares_whole_segments() {
        assert!(is_subtype("/obj/item", "/obj/item"));
        assert!(is_subtype("/obj/item/x", "/obj/item"));
        assert!(is_subtype("/obj/item/x", "/obj/item/"));
        assert!(!is_subtype("/obj/itemx", "/obj/item"));
        assert!(!is_subtype("/obj", "/obj/item"));
    }

    #[test]
    fn atom_kinds() {
        assert_eq!(atom_kind("/area/hall"), AtomKind::Area);
        assert_eq!(atom_kind("/area"), AtomKind::Area);
        assert_eq!(atom_kind("/turf/simulated/floor"), AtomKind::Turf);
        assert_eq!(atom_kind("/obj/item"), AtomKind::Movable);
        assert_eq!(atom_kind("/mob/living"), AtomKind::Movable);
        assert_eq!(atom_kind("/areas_are_not_this"), AtomKind::Movable);
        assert!(AtomKind::Movable < AtomKind::Turf && AtomKind::Turf < AtomKind::Area);
    }

    #[test]
    fn filters() {
        let exact = TypeFilter::exact("/obj/item");
        assert!(exact.matches("/obj/item"));
        assert!(!exact.matches("/obj/item/x"));
        let sub = TypeFilter::with_subtypes("/obj/item");
        assert!(sub.matches("/obj/item"));
        assert!(sub.matches("/obj/item/x"));
        assert!(!sub.matches("/obj/itemx"));
    }

    #[test]
    fn filter_kinds() {
        assert_eq!(
            TypeFilter::with_subtypes("/turf").kind(),
            Some(AtomKind::Turf)
        );
        assert_eq!(
            TypeFilter::with_subtypes("/obj/item").kind(),
            Some(AtomKind::Movable)
        );
        assert_eq!(TypeFilter::with_subtypes("/atom").kind(), None);
        assert_eq!(TypeFilter::exact("/atom").kind(), Some(AtomKind::Movable));
    }
}
