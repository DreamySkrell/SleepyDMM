//! Which types are hidden in the map view, as StrongDMM's `PathsFilter` (`dmapi/dm/paths_filter.go`).
//!
//! Hiding a type hides its subtypes (by path, as the environment tree shows them), and showing a
//! type shows them again. StrongDMM does this by adding or removing every descendant path; here a
//! rule is stored for the toggled path only and a lookup walks up the path to the nearest rule,
//! which gives the same result without listing 20,000 `/obj` subtypes.
//!
//! This is a view setting: it never changes a map.

use std::collections::BTreeMap;

/// Hidden types, by path.
#[derive(Debug, Clone, Default)]
pub struct Visibility {
    /// `true` hides the path and its subtypes, `false` shows them (under a hidden parent).
    rules: BTreeMap<String, bool>,
    /// Bumped on every change, so caches can tell they're out of date.
    generation: u64,
}

impl Visibility {
    pub fn new() -> Visibility {
        Visibility::default()
    }

    /// Changes whenever what is hidden may have changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// True if nothing is hidden.
    pub fn shows_all(&self) -> bool {
        !self.rules.values().any(|&hidden| hidden)
    }

    /// True if atoms of this type are hidden.
    pub fn is_hidden(&self, path: &str) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let mut current = path;
        loop {
            if let Some(&hidden) = self.rules.get(current) {
                return hidden;
            }
            match parent_path(current) {
                Some(parent) => current = parent,
                None => return false,
            }
        }
    }

    pub fn is_visible(&self, path: &str) -> bool {
        !self.is_hidden(path)
    }

    /// True if some subtype of `path` (not `path` itself) is hidden. The environment tree shows
    /// such a type's checkbox as partly checked.
    pub fn has_hidden_subtype(&self, path: &str) -> bool {
        let prefix = format!("{path}/");
        self.rules
            .range(prefix.clone()..)
            .take_while(|(rule, _)| rule.starts_with(&prefix))
            .any(|(_, &hidden)| hidden)
    }

    /// Hides or shows a type and all its subtypes.
    pub fn set_hidden(&mut self, path: &str, hidden: bool) {
        let prefix = format!("{path}/");
        let below: Vec<String> = self
            .rules
            .range(prefix.clone()..)
            .take_while(|(rule, _)| rule.starts_with(&prefix))
            .map(|(rule, _)| rule.clone())
            .collect();
        for rule in below {
            self.rules.remove(&rule);
        }
        self.rules.remove(path);
        // Only keep a rule that differs from what the parent already says.
        let inherited = parent_path(path).is_some_and(|parent| self.is_hidden(parent));
        if inherited != hidden {
            self.rules.insert(path.to_owned(), hidden);
        }
        self.generation += 1;
    }

    /// Hides a visible type, or shows a hidden one, with its subtypes.
    pub fn toggle(&mut self, path: &str) {
        self.set_hidden(path, !self.is_hidden(path));
    }

    /// Shows everything.
    pub fn clear(&mut self) {
        self.rules.clear();
        self.generation += 1;
    }

    /// Shows everything but `hidden` (with their subtypes), e.g. everything but areas.
    pub fn show_all_except<S: AsRef<str>>(&mut self, hidden: &[S]) {
        self.clear();
        for path in hidden {
            self.set_hidden(path.as_ref(), true);
        }
    }

    /// The stored rules, for saving: each toggled path and whether it is hidden.
    pub fn rules(&self) -> impl Iterator<Item = (&str, bool)> {
        self.rules
            .iter()
            .map(|(path, &hidden)| (path.as_str(), hidden))
    }

    /// Visibility with these rules, as [`rules`](Self::rules) gave them.
    pub fn from_rules(rules: impl IntoIterator<Item = (String, bool)>) -> Visibility {
        Visibility {
            rules: rules.into_iter().collect(),
            generation: 0,
        }
    }

    /// True if every one of `paths` is hidden: a preset filter of them is off.
    pub fn all_hidden<S: AsRef<str>>(&self, paths: &[S]) -> bool {
        paths.iter().all(|path| self.is_hidden(path.as_ref()))
    }

    /// A preset filter's click: shows all of `paths` if they are all hidden, else hides them all.
    pub fn toggle_all<S: AsRef<str>>(&mut self, paths: &[S]) {
        let hidden = !self.all_hidden(paths);
        for path in paths {
            self.set_hidden(path.as_ref(), hidden);
        }
    }

    /// Of the types under `among` (e.g. `/obj` and `/mob`), shows only `paths`, with their
    /// subtypes. Types outside `among` stay as they are.
    pub fn show_only<S: AsRef<str>, T: AsRef<str>>(&mut self, paths: &[S], among: &[T]) {
        for root in among {
            self.set_hidden(root.as_ref(), true);
        }
        for path in paths {
            self.set_hidden(path.as_ref(), false);
        }
    }
}

/// `/obj/item` for `/obj/item/tool`; `None` for `/obj`.
fn parent_path(path: &str) -> Option<&str> {
    match path.rfind('/') {
        Some(0) | None => None,
        Some(index) => Some(&path[..index]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_subtypes() {
        let mut v = Visibility::new();
        assert!(v.shows_all());
        assert!(v.is_visible("/obj/item"));

        v.toggle("/obj/item");
        assert!(v.is_hidden("/obj/item"));
        assert!(v.is_hidden("/obj/item/tool/wrench"));
        assert!(v.is_visible("/obj"));
        // Whole segments: /obj/itemx is not a subtype.
        assert!(v.is_visible("/obj/itemx"));
        assert!(v.has_hidden_subtype("/obj"));
        assert!(!v.has_hidden_subtype("/obj/item"));
        assert!(!v.has_hidden_subtype("/turf"));
        assert!(!v.shows_all());

        v.toggle("/obj/item");
        assert!(v.is_visible("/obj/item/tool"));
        assert!(v.shows_all());
        assert!(!v.has_hidden_subtype("/obj"));
    }

    #[test]
    fn show_under_hidden_parent() {
        let mut v = Visibility::new();
        v.set_hidden("/obj", true);
        v.toggle("/obj/machinery");
        assert!(v.is_hidden("/obj/item"));
        assert!(v.is_visible("/obj/machinery/door"));
        // A shown subtype under a hidden parent doesn't count as a hidden subtype.
        assert!(!v.has_hidden_subtype("/obj"));

        v.toggle("/obj/machinery/door/airlock");
        assert!(v.is_hidden("/obj/machinery/door/airlock/glass"));
        assert!(v.is_visible("/obj/machinery/door"));
        assert!(v.has_hidden_subtype("/obj/machinery"));

        // Showing the parent shows every subtype again.
        v.toggle("/obj");
        assert!(v.is_visible("/obj/item"));
        assert!(v.is_visible("/obj/machinery/door/airlock/glass"));
        assert!(v.shows_all());
    }

    #[test]
    fn generation_and_clear() {
        let mut v = Visibility::new();
        let start = v.generation();
        v.toggle("/area");
        v.toggle("/mob/living");
        assert!(v.generation() > start);
        let before = v.generation();
        v.clear();
        assert!(v.generation() > before);
        assert!(v.is_visible("/area/space"));
        assert!(v.is_visible("/mob/living/carbon"));
    }

    #[test]
    fn presets() {
        let pipes = ["/obj/pipe", "/obj/machinery/vent"];
        let mut v = Visibility::new();
        assert!(!v.all_hidden(&pipes));
        v.toggle_all(&pipes);
        assert!(v.all_hidden(&pipes));
        assert!(v.is_hidden("/obj/pipe/manifold"));
        assert!(v.is_visible("/obj/machinery"));
        v.toggle_all(&pipes);
        assert!(v.shows_all());

        // Partly hidden: a click hides the rest.
        v.set_hidden("/obj/pipe", true);
        v.toggle_all(&pipes);
        assert!(v.all_hidden(&pipes));
        v.clear();

        // Only pipes among objs and mobs: turfs and areas stay as they were.
        v.set_hidden("/area", true);
        v.set_hidden("/obj/item", false);
        v.show_only(&pipes, &["/obj", "/mob"]);
        assert!(v.is_visible("/obj/pipe/manifold"));
        assert!(v.is_visible("/obj/machinery/vent"));
        assert!(v.is_hidden("/obj/machinery"));
        assert!(v.is_hidden("/obj/item"));
        assert!(v.is_hidden("/mob/living"));
        assert!(v.is_hidden("/area/hall"));
        assert!(v.is_visible("/turf/floor"));

        // Only pipes among everything.
        v.show_only(&pipes, &["/area", "/turf", "/obj", "/mob"]);
        assert!(v.is_hidden("/turf/floor"));
        assert!(v.is_visible("/obj/pipe"));
    }

    #[test]
    fn show_all_but_areas() {
        let mut v = Visibility::new();
        v.set_hidden("/obj", true);
        v.set_hidden("/area/hall", false);
        v.show_all_except(&["/area"]);
        assert!(v.is_visible("/obj/item"));
        assert!(v.is_hidden("/area/hall"));
        v.show_all_except::<&str>(&[]);
        assert!(v.shows_all());
    }

    #[test]
    fn rules_round_trip() {
        let mut v = Visibility::new();
        v.set_hidden("/obj", true);
        v.set_hidden("/obj/pipe", false);
        v.set_hidden("/area", true);
        let rules: Vec<(String, bool)> = v.rules().map(|(p, h)| (p.to_owned(), h)).collect();
        let back = Visibility::from_rules(rules);
        for path in ["/obj/item", "/obj/pipe/a", "/area/x", "/turf/y"] {
            assert_eq!(back.is_hidden(path), v.is_hidden(path), "{path}");
        }
    }

    #[test]
    fn unknown_and_root_paths() {
        let mut v = Visibility::new();
        v.toggle("/turf");
        // Types the codebase doesn't have follow their path all the same.
        assert!(v.is_hidden("/turf/no_such_type"));
        assert!(v.is_visible(""));
        assert!(v.is_visible("/"));
        assert_eq!(parent_path("/turf"), None);
        assert_eq!(parent_path("/turf/a/b"), Some("/turf/a"));
    }
}
