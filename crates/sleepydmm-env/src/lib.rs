//! SleepyDMM environment: a parsed DM codebase.
//!
//! - [`Environment`]: the `.dme` parsed by SpacemanDMM's `dreammaker`, its atom type tree and var
//!   lookup (instance vars over type vars over parent types).
//! - [`RenderVars`]: the compile-time vars an instance is drawn with.
//! - [`IconCache`], [`SpriteAtlas`]: `.dmi` loading, picking the frame an atom shows, and packing
//!   frames into an [`Atlas`] the UI uploads to the GPU.
//! - [`check_prefabs`]: which map instances can't be drawn, and why.
//! - [`CodebaseConfig`]: codebase-specific rules from `configs/*.toml`.

mod access;
mod atlas;
mod check;
mod config;
mod environment;
mod icons;
mod render;
mod sprites;

use std::path::PathBuf;

pub use access::{AccessDatum, AccessIds};
pub use atlas::{Atlas, AtlasSlot, Page, Region};
pub use check::{CheckReport, check_prefabs};
pub use config::{
    Access, AutoDecals, Autopipe, Autowire, CONFIG_VERSION, CodebaseConfig, DIR_NAMES, DeviceRule,
    DocComments, DoorLayer, DoorMarkings, DoorPaint, FilterPreset, LightFixture, Lighting,
    MirrorDirs, NightMode, Orient, PaintMarker, PixelOffsets, PortRule, PortShape, Route,
    SelectRoom, SmoothFlags, SmoothHints, Smoothing, SpawnedPart, Spawner, Starlight, Tables,
    TurfCost, VarIs, WallMaterial, WireRoute,
};
pub use environment::{EnvStats, Environment, TypeId, VarValue, is_subpath};
pub use icons::{IconCache, IconId, Sprite, SpriteError, select_frame};
pub use render::{DrawOrder, RenderVars, SOUTH, parse_color};
pub use sprites::{Layer, PLACEHOLDER_SIZE, SpriteAtlas, SpriteSlot};

pub use dmm_tools::dmi::IconFile;

#[derive(Debug, thiserror::Error)]
pub enum EnvError {
    #[error("failed to load environment {path}: {message}")]
    Load { path: PathBuf, message: String },
    #[error("bad codebase config {file}: {message}")]
    Config { file: String, message: String },
}
