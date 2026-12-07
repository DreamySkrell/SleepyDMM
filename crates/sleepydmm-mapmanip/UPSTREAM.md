# Where `src/mapmanip` comes from

`src/mapmanip/` is a copy of Aurora's `rust/bapi/src/mapmanip/`
(https://github.com/Aurorastation/Aurora.3), at commit `6f93f87923`
("BAPI - mapmanip RepeatManipulations helper (#23097)", 2026-09-22), with line endings made LF.
It is copied rather than depended on because bapi is built only as a `cdylib` (with `byondapi`),
which Cargo can't link as a library.

The copy is changed only where needed, and every change has a `// sleepydmm:` comment (or
`/* sleepydmm: ... */` inside a line). They call `src/hooks.rs`, which is ours:

- `mod.rs`: bapi's `test.rs` is not compiled (it calls bapi's ffi functions and reads Aurora's
  `maps/`); our tests are in `sleepydmm-core` (`src/mapmanip.rs` and `tests/aurora.rs`).
- `mod.rs`: `apply_manipulations` is `pub`.
- `mod.rs`: submaps files are read with `hooks::submaps_map` (open maps in place of files).
- `mod.rs`, `procgen/mod.rs`: `rand::thread_rng()` is `hooks::thread_rng()` (seeded).
- `mod.rs`: candidates go through `hooks::candidates` (fixed order, pinned variants).
- `mod.rs`: each insertion is recorded with `hooks::inserted`.

`lib.rs` keeps `cargo fmt` and clippy off the copy, so it stays as upstream wrote it.

## Updating

1. Note the Aurora commit: `git -C <Aurora.3> log -1 --format="%h %s (%cs)" -- rust/bapi/src/mapmanip`
2. Replace `src/mapmanip/` with the new upstream folder (without `test-out/` contents), convert
   `.rs` files to LF, and apply the marked changes again (`git diff` against the old copy shows
   them).
3. If upstream added a manipulation type, check `sleepydmm_core::mapmanip` (which handles each
   type for the preview) and the checks there.
4. `cargo test -p sleepydmm-core` and the Aurora test
   (`SLEEPYDMM_AURORA_DIR=... cargo test --release -p sleepydmm-core --test aurora`).
5. Update the commit above.
