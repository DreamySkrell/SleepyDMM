//! SleepyDMM editor core: editor state, undo/redo and edits, without UI.
//!
//! Map edits themselves (`Op`, `Transaction`, `GridMap::apply`) live in `sleepydmm-map`, so that
//! nothing outside that crate can change a map's tiles any other way. This crate adds the
//! [`Document`] (an open map with undo/redo) and edits built from ops ([`bulk`]).

pub mod bulk;
mod document;
pub mod inspect;
pub mod view;

pub use document::Document;

pub use sleepydmm_env as env;
pub use sleepydmm_map as map;
