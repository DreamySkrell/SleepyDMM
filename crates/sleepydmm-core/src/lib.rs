//! SleepyDMM editor core: editor state, undo/redo and edits, without UI.
//!
//! Map edits themselves (`Op`, `Transaction`, `GridMap::apply`) live in `sleepydmm-map`, so that
//! nothing outside that crate can change a map's tiles any other way. This crate adds the
//! [`Document`] (an open map with undo/redo), edits built from ops ([`bulk`], [`tile_edit`]) and
//! the auto-tools ([`autoconnect`], [`autodecal`]), the map tools ([`tools`]) with their [`selection`] and [`clipboard`], the [`workspace`] of open
//! maps and the panes that show them (arranged by a [`layout`]), the [`scratchpad`], and pictures
//! of maps ([`screenshot`]).

pub mod access;
pub mod autoconnect;
pub mod autodecal;
pub mod bulk;
pub mod clipboard;
pub mod closed_tabs;
mod comment_text;
pub mod doc_comments;
mod document;
pub mod inspect;
pub mod layout;
pub mod list_selection;
pub mod map_size;
pub mod mapmanip;
pub mod orient;
pub mod prefabs;
pub mod rebase;
pub mod scratchpad;
pub mod screenshot;
pub mod search;
pub mod selection;
pub mod shapes;
pub mod tile_edit;
pub mod tools;
pub mod unknown_types;
pub mod var_edit;
pub mod var_input;
pub mod view;
pub mod workspace;

pub use document::Document;

pub use sleepydmm_env as env;
pub use sleepydmm_map as map;
