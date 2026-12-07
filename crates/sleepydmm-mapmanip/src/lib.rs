//! Aurora's mapmanip: the map manipulations the game runs as it loads a map that has a `.jsonc`
//! config next to it.
//!
//! [`mapmanip`] is a copy of `Aurora.3/rust/bapi/src/mapmanip`, kept as close to it as possible so
//! that it can be copied again when it changes there. Our changes to it are few, and each is
//! marked with a `// sleepydmm:` comment; they call into [`hooks`], which is ours. See
//! `UPSTREAM.md` for where it was copied from and how to update it.
//!
//! The rest of SleepyDMM uses it through `sleepydmm_core::mapmanip`, not directly.

// bapi names SpacemanDMM's `dmm-tools` crate `dmmtools`.
extern crate dmm_tools as dmmtools;

pub mod hooks;

// The copied code is formatted and linted as upstream, not here.
#[rustfmt::skip]
#[allow(warnings, clippy::all, clippy::pedantic)]
pub mod mapmanip;
