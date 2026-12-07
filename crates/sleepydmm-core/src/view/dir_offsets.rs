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
        let rule = match self.rule_of.get(&prefab.path) {
            Some(&rule) => rule,
            None => {
                let rule = self
                    .rules
                    .iter()
                    .enumerate()
                    .filter_map(|(index, rule)| {
                        let base = rule.types.iter().filter(|b| is_subpath(&prefab.path, b));
                        Some((base.map(String::len).max()?, index))
                    })
                    .max_by_key(|&(length, _)| length)
                    .map(|(_, index)| index);
                self.rule_of.insert(prefab.path.clone(), rule);
                rule
            }
        }?;
        let dir = env.render_vars(prefab).dir;
        let (name, _) = DIR_NAMES.iter().find(|&&(_, d)| d == dir)?;
        self.rules[rule].offsets.get(*name).copied()
    }
}
