//! The pixel offsets the codebase config's `[[pixel_offsets]]` gives atoms by their dir.

use std::collections::HashMap;

use sleepydmm_env::{DIR_NAMES, Environment, PixelOffsets, is_subpath};
use sleepydmm_map::Prefab;

/// `[[pixel_offsets]]` rules, with the rule each type falls under remembered.
#[derive(Debug, Default)]
pub(crate) struct DirOffsets {
    rules: Vec<PixelOffsets>,
    /// Which rule a type (by path) falls under.
    rule_of: HashMap<String, Option<usize>>,
}

impl DirOffsets {
    pub fn new(rules: Vec<PixelOffsets>) -> DirOffsets {
        DirOffsets {
            rules,
            rule_of: HashMap::new(),
        }
    }

    /// The offset an atom gets by its dir, if a rule (the one of the longest type path) gives
    /// one for its dir.
    pub fn offset(&mut self, env: &Environment, prefab: &Prefab) -> Option<[i32; 2]> {
        if self.rules.is_empty() {
            return None;
        }
        self.offset_at(&prefab.path, env.render_vars(prefab).dir)
    }

    /// The offset a rule gives atoms of this type with this dir, if one does.
    pub fn offset_at(&mut self, path: &str, dir: i32) -> Option<[i32; 2]> {
        let rule = self.rule(path)?;
        let (name, _) = DIR_NAMES.iter().find(|&&(_, d)| d == dir)?;
        self.rules[rule].offsets.get(*name).copied()
    }

    /// True if the rule for this type gives offsets (for some dir).
    pub fn covers(&mut self, path: &str) -> bool {
        self.rule(path)
            .is_some_and(|rule| !self.rules[rule].offsets.is_empty())
    }

    /// Which rule the type falls under: the one of the longest type path that covers it.
    fn rule(&mut self, path: &str) -> Option<usize> {
        if self.rules.is_empty() {
            return None;
        }
        match self.rule_of.get(path) {
            Some(&rule) => rule,
            None => {
                let rule = self
                    .rules
                    .iter()
                    .enumerate()
                    .filter_map(|(index, rule)| {
                        let base = rule.types.iter().filter(|b| is_subpath(path, b));
                        Some((base.map(String::len).max()?, index))
                    })
                    .max_by_key(|&(length, _)| length)
                    .map(|(_, index)| index);
                self.rule_of.insert(path.to_owned(), rule);
                rule
            }
        }
    }
}
