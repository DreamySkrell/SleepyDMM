# CLAUDE.md

SleepyDMM: a Rust + egui map editor for SS13 `.dmm` maps, targeting Aurora. It reached parity with
StrongDMM in stage 4; now the aim is a better editor, not a copy.

**Read [DESIGN.md](DESIGN.md) before starting work.** It holds the decisions, architecture and
roadmap. When you finish a roadmap item, tick it there. When a decision changes, update it there in
the same commit.

## Rules

- **Do not reopen settled decisions** (DESIGN.md, "Key decisions" and "Non-goals"): no web/WASM
  build, no hand-written `.dmm`/`.dm`/`.dmi` parsers (use SpacemanDMM).
- **Headless first.** Map and editing logic goes in `sleepydmm-map`/`sleepydmm-env`/`sleepydmm-core`,
  never in `sleepydmm-app`. The app only turns input into core calls and draws core output.
- **Every edit is an `Op`/`Transaction`** applied with `GridMap::apply` (in `sleepydmm-map`, which
  keeps grid mutation private), usually through `sleepydmm_core::Document` for undo/redo.
- **Every op and tool gets tests**, including that undoing restores the original state.
- **Minimal diffs:** any change to saving must keep the corpus round-trip test passing. Currently
  all 351 Aurora maps round-trip byte-identical, and a one-tile edit changes only the lines it
  needs; both must stay true.
- **Never write var values with SpacemanDMM's `Constant` `Display`, or maps with its
  `Map::to_writer`.** They corrupt strings containing `\"` and shrink key lengths. Use
  `sleepydmm_map::format_value` and `GridMap::save` (DESIGN.md, "Saving and keys").
- **Codebase-specific behaviour** (wall types, pipes, decals, ...) belongs in `configs/aurora.toml`,
  not hardcoded in Rust.
- **Don't read StrongDMM's source** (it costs a lot of tokens and is no longer the reference).
  Design behaviour on its merits, and ask the user when unsure. Only exception: hotkeys, which
  follow StrongDMM's (https://github.com/SpaiR/StrongDMM) so mappers feel at home.
- **`crates/sleepydmm-mapmanip/src/mapmanip/` is a copy of Aurora's code.** Change it only with
  marked `// sleepydmm:` hooks, and keep `UPSTREAM.md` up to date (DESIGN.md, "Mapmanip").
- **SpacemanDMM** is a git dependency pinned to rev `6c5a751`, the same rev as Aurora's `rust/bapi`.
  Bump it only on purpose.
- Coordinates are 1-based (x, y, z), as in game.
- When running the CLI from a shell, Git Bash rewrites `/obj/...` arguments into Windows paths; use
  PowerShell or `MSYS_NO_PATHCONV=1`.

## Commands

```
cargo build
cargo test                          # unit tests; corpus tests are skipped
cargo clippy --all-targets -- -D warnings
cargo fmt
```

The corpus test (all Aurora maps, about a minute), the Aurora environment test and the Aurora
sanitize test run only when the Aurora checkout path is set.
On this machine that is:

```
SLEEPYDMM_AURORA_DIR=D:/Git/Aurora.3 cargo test -p sleepydmm-map --test corpus -- --nocapture
SLEEPYDMM_AURORA_DIR=D:/Git/Aurora.3 cargo test -p sleepydmm-env --test aurora -- --nocapture
SLEEPYDMM_AURORA_DIR=D:/Git/Aurora.3 cargo test --release -p sleepydmm-core --test aurora -- --nocapture
```

Tools:

```
cargo run -p sleepydmm-cli -- roundtrip -v <file.dmm or dir>   # report save diffs; --write to apply
cargo run -p sleepydmm-cli -- set-var|remove-var|replace|delete <file.dmm or dir> -t <type> [--subtypes] [--dry-run] ...
cargo run -p sleepydmm-cli -- diff <before.dmm> <after.dmm>      # tile-by-tile, keys ignored
cargo run --release -p sleepydmm-cli -- autopipe|autowire <file.dmm or dir> --dme <file.dme> [--dry-run]
cargo run --release -p sleepydmm-cli -- orient <file.dmm or dir> cw|ccw|180|flip-h|flip-v --dme <file.dme> [--dry-run]
cargo run --release -p sleepydmm-cli -- mapmanip <file.dmm or dir> [--seed N] [--check] [--dme <file.dme>]   # writes x.mapmanipout.dmm
cargo run --release -p sleepydmm-cli -- env-info D:/Git/Aurora.3/aurorastation.dme [-t <type>]   # stats; a type's vars
cargo run --release -p sleepydmm-cli -- env-check D:/Git/Aurora.3/aurorastation.dme D:/Git/Aurora.3/maps   # can every atom be drawn
cargo run --release -p sleepydmm-app -- --dme <file.dme> --map <file.dmm> [--bench 4]   # render spike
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
- Commits: Claude may commit without asking, once a piece of work is done and fmt, clippy and tests
  pass. Commit straight to `main`; no branches or PRs. Short imperative summary line.
