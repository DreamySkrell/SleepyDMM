# CLAUDE.md

SleepyDMM: a Rust + egui map editor for SS13 `.dmm` maps, modelled on StrongDMM, targeting Aurora.

**Read [DESIGN.md](DESIGN.md) before starting work.** It holds the decisions, architecture and
roadmap. When you finish a roadmap item, tick it there. When a decision changes, update it there in
the same commit.

## Rules

- **Do not reopen settled decisions** (DESIGN.md, "Key decisions" and "Non-goals"): no web/WASM
  build, no hand-written `.dmm`/`.dm`/`.dmi` parsers (use SpacemanDMM).
- **Headless first.** Map and editing logic goes in `sleepydmm-map`/`sleepydmm-env`/`sleepydmm-core`,
  never in `sleepydmm-app`. The app only turns input into core calls and draws core output.
- **Every edit is an `Op`/`Transaction`** applied through core. No mutating map state any other way.
- **Every op and tool gets tests**, including that undoing restores the original state.
- **Minimal diffs:** any change to saving must keep the corpus round-trip test passing. Currently
  all 351 Aurora maps round-trip byte-identical, and that must stay true.
- **Never write var values with SpacemanDMM's `Constant` `Display`, or maps with its
  `Map::to_writer`.** They corrupt strings containing `\"` and shrink key lengths. Use
  `sleepydmm_map::format_value` and `GridMap::save` (DESIGN.md, "Saving and keys").
- **Codebase-specific behaviour** (wall types, pipes, decals, ...) belongs in `configs/aurora.toml`,
  not hardcoded in Rust.
- **Match StrongDMM** for parity features. When unsure how StrongDMM behaves, read its source
  (https://github.com/SpaiR/StrongDMM) rather than guessing.
- **SpacemanDMM** is a git dependency pinned to rev `6c5a751`, the same rev as Aurora's `rust/bapi`.
  Bump it only on purpose.
- Coordinates are 1-based (x, y, z), as in game and StrongDMM.

## Commands

```
cargo build
cargo test                          # unit tests; corpus tests are skipped
cargo clippy --all-targets -- -D warnings
cargo fmt
```

The corpus test (all Aurora maps, about a minute) runs only when the Aurora checkout path is set.
On this machine that is:

```
SLEEPYDMM_AURORA_DIR=D:/Git/Aurora.3 cargo test -p sleepydmm-map --test corpus -- --nocapture
```

Tools:

```
cargo run -p sleepydmm-cli -- roundtrip -v <file.dmm or dir>   # report save diffs; --write to apply
cargo run --release -p sleepydmm-cli -- env-info D:/Git/Aurora.3/aurorastation.dme
cargo run --release -p sleepydmm-app -- --map <file.dmm> [--bench 4]   # render spike
```

## Useful local paths (author's machine)

- Aurora checkout: `D:\Git\Aurora.3` (`aurorastation.dme`; maps under `maps/`, TGM format, LF).
- Example map: `D:\Git\Aurora.3\maps\away\scenarios\cryo_outpost\cryo_outpost.dmm`.
- Aurora's Rust tools, by the same author, are a source to copy from:
  `D:\Git\Aurora.3\rust\bapi\src\mapmanip\` (map model, submap insert/extract) and
  `D:\Git\Aurora.3\rust\bapi\src\misc\` (autopipe, autowire).
- Local SpacemanDMM checkout: `D:\Git\SpacemanDMM`.
- Ignore `D:\Git\dmm_parser_rs`.

## Conventions

- Windows is the only platform. Paths in code use `std::path`, never hardcoded separators.
- Errors: `eyre` in binaries and tests, typed errors (`thiserror`) at library crate boundaries.
- Commit messages: short imperative summary line. Commit only when asked.
