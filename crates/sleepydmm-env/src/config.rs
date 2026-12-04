//! Codebase config: the rules that differ between SS13 codebases (`configs/*.toml`).
//!
//! The configs in the repository's `configs/` folder are built into the program, and the one
//! whose `dme` matches the loaded environment's `.dme` file name is used. A config file can also
//! be given explicitly, e.g. to try changes without rebuilding.

use std::path::Path;

use serde::Deserialize;

use crate::EnvError;

/// The config format version this build reads.
pub const CONFIG_VERSION: u32 = 1;

/// Configs built into the program: (file name, contents).
const BUILTIN: &[(&str, &str)] = &[("aurora.toml", include_str!("../../../configs/aurora.toml"))];

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodebaseConfig {
    /// Format version; must be [`CONFIG_VERSION`].
    pub version: u32,
    /// Display name of the codebase.
    pub name: String,
    /// File name of the codebase's `.dme`, e.g. `aurorastation.dme`. Matched without case.
    pub dme: String,
    /// Visibility presets for the environment panel, shown after Area, Turf, Obj and Mob.
    #[serde(default)]
    pub filters: Vec<FilterPreset>,
    /// What bounds a room for the tile menu's Select Room.
    #[serde(default)]
    pub select_room: SelectRoom,
}

/// The types that stop Select Room's flood fill: a tile holding one is a room boundary.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectRoom {
    /// Boundary types, with their subtypes.
    #[serde(default)]
    pub stop: Vec<String>,
    /// Types, with their subtypes, taken back out of `stop` (e.g. firedoors among doors).
    #[serde(default)]
    pub except: Vec<String>,
}

/// A named group of types the environment panel can hide or show at once, e.g. all pipes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterPreset {
    pub name: String,
    /// Types it covers, with their subtypes.
    pub paths: Vec<String>,
}

impl CodebaseConfig {
    /// Parses a config. `source` names it in errors.
    pub fn parse(text: &str, source: &str) -> Result<CodebaseConfig, EnvError> {
        let error = |message: String| EnvError::Config {
            file: source.to_owned(),
            message,
        };
        let config: CodebaseConfig = toml::from_str(text).map_err(|e| error(e.to_string()))?;
        if config.version != CONFIG_VERSION {
            return Err(error(format!(
                "version {} is not supported (expected {CONFIG_VERSION})",
                config.version
            )));
        }
        for filter in &config.filters {
            if let Some(path) = filter.paths.iter().find(|p| !p.starts_with('/')) {
                return Err(error(format!(
                    "filter {:?}: {path:?} is not a type path",
                    filter.name
                )));
            }
        }
        let room = &config.select_room;
        if let Some(path) = room
            .stop
            .iter()
            .chain(&room.except)
            .find(|p| !p.starts_with('/'))
        {
            return Err(error(format!("select_room: {path:?} is not a type path")));
        }
        Ok(config)
    }

    /// Reads a config file.
    pub fn load(path: &Path) -> Result<CodebaseConfig, EnvError> {
        let source = path.display().to_string();
        let text = std::fs::read_to_string(path).map_err(|e| EnvError::Config {
            file: source.clone(),
            message: e.to_string(),
        })?;
        CodebaseConfig::parse(&text, &source)
    }

    /// The configs built into the program.
    pub fn builtin() -> Vec<CodebaseConfig> {
        BUILTIN
            .iter()
            .map(|(name, text)| {
                CodebaseConfig::parse(text, name).expect("built-in configs are tested to parse")
            })
            .collect()
    }

    /// The built-in config for a `.dme`, matched by file name.
    pub fn for_dme(dme: &Path) -> Option<CodebaseConfig> {
        let file_name = dme.file_name()?.to_str()?;
        CodebaseConfig::builtin()
            .into_iter()
            .find(|config| config.dme.eq_ignore_ascii_case(file_name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_configs_parse() {
        for (name, text) in BUILTIN {
            CodebaseConfig::parse(text, name).unwrap();
        }
    }

    #[test]
    fn aurora_is_picked_by_dme_name() {
        let config = CodebaseConfig::for_dme(Path::new("D:/Git/Aurora.3/AuroraStation.dme"));
        assert_eq!(config.unwrap().name, "Aurora");
        assert!(CodebaseConfig::for_dme(Path::new("tgstation.dme")).is_none());
    }

    #[test]
    fn unknown_keys_and_versions_are_rejected() {
        let ok = "version = 1\nname = \"X\"\ndme = \"x.dme\"\n";
        assert!(CodebaseConfig::parse(ok, "test").is_ok());
        let typo = format!("{ok}walls = []\n");
        assert!(CodebaseConfig::parse(&typo, "test").is_err());
        let future = ok.replace("version = 1", "version = 2");
        let error = CodebaseConfig::parse(&future, "test").unwrap_err();
        assert!(error.to_string().contains("version 2"), "{error}");
    }

    #[test]
    fn filters() {
        let ok = "version = 1
name = \"X\"
dme = \"x.dme\"
";
        assert!(
            CodebaseConfig::parse(ok, "test")
                .unwrap()
                .filters
                .is_empty()
        );
        let with = format!(
            "{ok}[[filters]]
name = \"Pipes\"
paths = [\"/obj/pipe\"]
"
        );
        let config = CodebaseConfig::parse(&with, "test").unwrap();
        assert_eq!(
            config.filters,
            [FilterPreset {
                name: "Pipes".to_owned(),
                paths: vec!["/obj/pipe".to_owned()],
            }]
        );
        let bad = with.replace("\"/obj/pipe\"", "\"obj/pipe\"");
        assert!(CodebaseConfig::parse(&bad, "test").is_err());
        let aurora = CodebaseConfig::for_dme(Path::new("aurorastation.dme")).unwrap();
        assert!(aurora.filters.iter().any(|f| f.name == "Pipes"));
    }

    #[test]
    fn select_room() {
        let ok = "version = 1
name = \"X\"
dme = \"x.dme\"
";
        let config = CodebaseConfig::parse(ok, "test").unwrap();
        assert_eq!(config.select_room, SelectRoom::default());
        let with = format!(
            "{ok}[select_room]
stop = [\"/turf/wall\"]
except = [\"/turf/wall/fake\"]
"
        );
        let config = CodebaseConfig::parse(&with, "test").unwrap();
        assert_eq!(config.select_room.stop, ["/turf/wall"]);
        assert_eq!(config.select_room.except, ["/turf/wall/fake"]);
        assert!(
            CodebaseConfig::parse(&with.replace("\"/turf/wall/fake\"", "\"fake\""), "test")
                .is_err()
        );
        let aurora = CodebaseConfig::for_dme(Path::new("aurorastation.dme")).unwrap();
        assert!(!aurora.select_room.stop.is_empty());
    }
}
