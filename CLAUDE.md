# CLAUDE.md

SleepyDMM: a Rust + egui map editor for SS13 `.dmm` maps, modelled on StrongDMM, targeting Aurora.

**Read [DESIGN.md](DESIGN.md) before starting work.** It holds the decisions, architecture and
roadmap. When you finish a roadmap item, tick it there. When a decision changes, update it there in
the same commit.

## Rules

- **Do not reopen settled decisions** (DESIGN.md, "Key decisions" and "Non-goals"): no web/WASM
  build, no hand-written `.dmm`/`.dm`/`.dmi` parsers (use SpacemanDMM), no byte-exact round-trip goal.
- **Headless first.** Map and editing logic goes in `sleepydmm-map`/`sleepydmm-env`/`sleepydmm-core`,
  never in `sleepydmm-app`. The app only turns input into core calls and draws core output.
- **Every edit is an `Op`/`Transaction`** applied through core. No mutating map state any other way.
- **Every op and tool gets tests**, including that undoing restores the original state.
- **Minimal diffs:** any change to saving must keep the corpus round-trip test passing and must not
  increase the number of changed lines.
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

Corpus tests (all Aurora maps and the `.dme`) run only when the Aurora checkout path is set.
On this machine that is:

```
SLEEPYDMM_AURORA_DIR=D:/Git/Aurora.3 cargo test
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
