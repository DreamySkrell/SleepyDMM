//! SleepyDMM environment: a parsed DM codebase.
//!
//! Stage 0: loads a `.dme` with SpacemanDMM's `dreammaker` and reports basic statistics.
//! Atom type extraction, icons and codebase config come in stage 2 (see `DESIGN.md`).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use dreammaker::objtree::ObjectTree;

#[derive(Debug, thiserror::Error)]
pub enum EnvError {
    #[error("failed to load environment {path}: {message}")]
    Load { path: PathBuf, message: String },
}

/// A parsed codebase.
pub struct Environment {
    pub dme: PathBuf,
    pub objtree: ObjectTree,
    /// Diagnostics reported by the parser, of any severity. The object tree is best-effort when
    /// there are errors.
    pub diagnostics: usize,
    pub load_time: Duration,
}

/// Counts of types in an environment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EnvStats {
    pub types: usize,
    pub areas: usize,
    pub turfs: usize,
    pub objs: usize,
    pub mobs: usize,
}

impl Environment {
    /// Parses the `.dme` and everything it includes. Takes seconds on a large codebase.
    pub fn load(dme: &Path) -> Result<Environment, EnvError> {
        let start = Instant::now();
        let context = dreammaker::Context::default();
        context.autodetect_config(dme);
        let objtree = context.parse_environment(dme).map_err(|e| EnvError::Load {
            path: dme.to_owned(),
            message: e.to_string(),
        })?;
        let diagnostics = context.errors().len();
        Ok(Environment {
            dme: dme.to_owned(),
            objtree,
            diagnostics,
            load_time: start.elapsed(),
        })
    }

    pub fn stats(&self) -> EnvStats {
        let mut stats = EnvStats::default();
        for ty in self.objtree.iter_types() {
            stats.types += 1;
            let path = ty.path.as_str();
            let counter = if is_subpath(path, "/area") {
                &mut stats.areas
            } else if is_subpath(path, "/turf") {
                &mut stats.turfs
            } else if is_subpath(path, "/obj") {
                &mut stats.objs
            } else if is_subpath(path, "/mob") {
                &mut stats.mobs
            } else {
                continue;
            };
            *counter += 1;
        }
        stats
    }
}

/// True if `path` is `parent` or below it, e.g. `/obj/item` is under `/obj` but `/object` is not.
pub fn is_subpath(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subpath_matches_whole_segments() {
        assert!(is_subpath("/obj", "/obj"));
        assert!(is_subpath("/obj/item", "/obj"));
        assert!(!is_subpath("/object", "/obj"));
        assert!(!is_subpath("/turf", "/obj"));
    }
}
