# SleepyDMM design

SleepyDMM is a map editor for Space Station 13 `.dmm` maps, written in Rust. It follows
[StrongDMM](https://github.com/SpaiR/StrongDMM): open a codebase (`.dme`), then edit its maps in tabs.
Aurora is the primary target.

This document records decisions and their reasons, the architecture, and the roadmap.
Update it when a decision changes or a roadmap item is done.

## Goals

- **StrongDMM parity first**, then improvements, then new features (see [Roadmap](#roadmap)).
- **Headless core.** All map editing lives in library crates with no UI dependency. Every operation
  is tested and can be used from the CLI and from scripts.
- **Minimal diffs.** Opening and saving a map makes no functional change, and an edit changes only
  the lines it has to. Saving must never rearrange or rekey the whole map.
- **Intuitive and workable UI.** It does not need to be pretty.

## Non-goals

- **Web/WASM build.** Dropped: SpacemanDMM's preprocessor needs a real file system, and loading a
  whole codebase in a browser is impractical. Windows desktop only.
- **Byte-exact round-trip of every possible input.** For example, classic (non-TGM) maps are saved
  as TGM. Unchanged Aurora maps do round-trip byte-identical, and must keep doing so (see
  [Saving](#saving-and-keys)).
- **Runtime fidelity.** We render compile-time vars only (`icon`, `icon_state`, `dir`, `pixel_x/y`,
  `layer`, `plane`, `color`, `alpha`). Smoothing, overlays and anything set in `Initialize()` are not
  shown. StrongDMM has the same limit, and it is fine for editing maps.
- **Generic multi-codebase design.** The code is codebase-agnostic where that is cheap, but
  codebase-specific behaviour is driven by config, and only Aurora's config is maintained.

## Key decisions

| Decision | Reason |
|---|---|
| Rust + egui/eframe | Simple immediate-mode UI. Move map rendering to a custom wgpu paint callback only if egui meshes prove too slow. |
| SpacemanDMM (git dependency) for parsing `.dm`, `.dmi` and `.dmm` | Mature and used by StrongDMM. We do not write our own parsers. Pinned to the same rev as Aurora's `rust/bapi` (`6c5a751`) so both tools behave the same; bump on purpose. |
| Our own TGM writer (a port of SpacemanDMM's `save_tgm`) | SpacemanDMM's writer can't keep the key length, and its value formatting corrupts some maps. See [Saving](#saving-and-keys). |
| GPL-3.0 | SpacemanDMM and StrongDMM are GPL-3.0. |
| Map model = grid of tiles that remember their original key | Gives minimal diffs. Taken from Aurora's mapmanip (see below). |
| Every edit is a data value (`Op`) | One code path for UI, undo/redo, CLI, scripts and tests. |
| Selection is a set of tiles, not a rectangle | Selecting a room by its walls is then just a flood fill. |
| Map diffs compare tiles, not keys | Key numbering is irrelevant to what changed. |
| Codebase rules in config files; `configs/aurora.toml` is committed | Walls, pipe/cable types, decal types etc. differ per codebase. |

## Architecture

Cargo workspace, every crate under `crates/`:

```
crates/
  sleepydmm-map    Map model (TileGrid of Tiles), load/save via SpacemanDMM dmm-tools,
                   key handling, tile-based diff. No UI and no codebase knowledge.
  sleepydmm-env    Loads a .dme with dreammaker: atom type tree, vars, icon lookups,
                   .dmi loading. Loads codebase config.
  sleepydmm-core   Editor state without UI: open maps, Ops, transactions, undo/redo,
                   selection, tools (place/fill/pick/delete...), visibility filters,
                   building the per-tile draw list.
  sleepydmm-cli    Command-line front end for scripting (roundtrip, set-var, replace, diff...).
  sleepydmm-app    eframe GUI.
configs/
  aurora.toml      Aurora-specific rules.
```

Dependencies go one way: `map` ← `env` ← `core` ← `cli`/`app`. Everything except `app` runs
headless.

### Map model

`sleepydmm-map` starts from Aurora's mapmanip core (`Aurora.3/rust/bapi/src/mapmanip/core/`). Its
author is this project's author, and it was copied in with permission.

- `Tile { key_suggestion: Option<TileKey>, prefabs: Vec<dmm::Prefab> }`: a tile's contents plus
  the key it had when loaded. `TileKey` is our own key index type, because `dmm::Key` is opaque.
- `TileGrid`: a flat `Vec<Tile>` indexed by 1-based `Coord3` (matching in-game and StrongDMM
  coordinates). Out-of-bounds coordinates return `None` rather than wrapping.
- `GridMap`: the grid plus what saving needs from the source file: key length, source dictionary,
  line ending and value spellings. `GridMap::from_file` loads through SpacemanDMM's `dmm::Map`.

### Saving and keys

Goal: no functional change, and the smallest possible diff.

Result: all 351 Aurora maps load and save **byte-identical**.

**Keys** (`assign_keys`). Tiles are visited in index order, so the result is deterministic:
1. A tile whose prefabs still match the source dictionary's entry for its key keeps that key.
   Duplicate dictionary entries (same prefabs under two keys) are kept as they are.
2. Otherwise it reuses a key that already has exactly its prefabs.
3. Otherwise it claims its own suggested key if no one has it yet. So when the only tile using a key
   is edited, the key keeps its name and only its dictionary entry changes.
4. Otherwise it gets the lowest free key.
5. Keys no tile uses are dropped.

Mapmanip's original `to_dict_map` gave a key to the first tile in grid order that claimed it. If an
edited tile came first, every unchanged tile sharing that key got renamed. Steps 1–3 fix this.

**Key length** never shrinks below the source file's. SpacemanDMM's `adjust_key_length` would shrink
it, rewriting every key in a small map with 3-character keys, and its `key_length` is private. This
is one reason we write files ourselves. The length grows only when keys run out, and then every key
changes; that can't be avoided.

**Writing** (`write_tgm`) is a port of SpacemanDMM's `save_tgm`. It always writes TGM (Aurora maps
are all TGM) and keeps the source file's line endings.

**Var values.** SpacemanDMM's `Constant` `Display` cannot be used to write values:
- Strings containing `\"` are written as `{"...\"..."}`. SpacemanDMM's own map reader reads the
  `"}` as the end of the var block and corrupts the prefab. Three Aurora maps, including
  `sccv_horizon.dmm`, hit this. Aurora's mapmanip uses the same writer, so it is affected too.
- Floats are rounded to 6 significant digits (`1234567` becomes `1.23457e+006`).
- Lists and numbers are respaced or reformatted (`list("a"="b")` becomes `list("a" = "b")`, and
  `5000000` becomes `5e+006`).

So:
- `ValueSpellings` evaluates every TGM var line of the source file with SpacemanDMM (the same
  evaluation its reader does) and remembers its text, keyed by var name and value. A saved value
  equal to one in the file is written with the file's text.
- Any other value (e.g. a new edit) goes through `format_value`. It writes strings in plain
  `"..."` (they keep their escapes, so this is safe) and whole numbers exactly, and passes
  everything else to `Display`.

To verify: compare the key rules with StrongDMM's save code, and match it where it differs.

### Environment

- `dreammaker` parses the `.dme` into an object tree. This is slow (seconds), so it runs on a
  background thread with progress shown in the UI.
- Extracted per atom type: path, parent, children, and vars with their inherited/declared values
  (both raw text and parsed constants). The rendering vars are resolved up front.
- Icons: `.dmi` files load lazily via SpacemanDMM's `dmi` support, are cached, and are packed into a
  texture atlas for the GPU. The correct frame is picked from `icon_state` and `dir`, handling 1, 4
  and 8 directions.

### Operations and undo

- An `Op` is a small atomic change, e.g. set a tile's prefab list, insert or remove a prefab at an
  index, set or remove an instance var, resize the map.
- Applying an `Op` returns its inverse. A `Transaction` is a list of ops and is one undo step.
- Tools (place, fill, delete, move selection, paste...) are functions from (state, input) to a
  `Transaction`. The UI, CLI and tests all go through the same `apply`.

### Rendering

- `sleepydmm-core` produces a draw list per tile: sprite, offset, color/alpha, and sort key
  (plane, layer, type order: area, turf, obj, mob). It is pure data and can be tested.
- `sleepydmm-app` turns draw lists into egui meshes using a texture atlas, with one cached mesh per
  chunk (e.g. 16×16 tiles) that is rebuilt only when the chunk changes.
- Visibility filters hide by type path, e.g. all `/area`. They are a view setting and never change the
  map.

### UI layout (as in StrongDMM)

- **Left:** environment tree of atom types, with a filter box and visibility toggles.
- **Centre:** map tabs and the map view, with a toolbar (tools), z-level controls, a status bar
  (hovered coordinates) and a right-click tile menu.
- **Top right:** prefabs (variants of the selected type) and search.
- **Bottom right:** variables of the selected instance or prefab.

### Mapmanip

Aurora's mapmanip inserts submaps into a parent map at runtime. The parent map contains marker atoms;
config lives in a `.jsonc` file next to the map. In SleepyDMM this means:
- **Preview:** render the parent map with the submaps inserted, as a view-only overlay, and let the
  user choose which variant to show.
- **Editing:** submap files are ordinary `.dmm` maps and open as normal tabs.

Insert/extract logic comes from the same mapmanip code (`tools/insert_submap.rs`,
`tools/extract_submap.rs`).

## Testing

- Every `Op` and tool has unit tests in its crate, including that applying the inverse restores the
  original state.
- Small fixture maps live in the repo, under each crate's `tests/fixtures/`.
- **Corpus test** (`crates/sleepydmm-map/tests/corpus.rs`): for every `.dmm` under an Aurora
  checkout, (a) load, save and reload; it must be functionally identical (tile by tile), and text
  changes are reported; (b) the same with value spellings removed, so every value goes through
  `format_value`. It runs only when the `SLEEPYDMM_AURORA_DIR` environment variable is set, so it is
  skipped elsewhere. It takes about a minute.
- Environment loading is tested against the Aurora `.dme` the same way, opt-in.

## Roadmap

### Stage 0 — foundations (done)
- [x] Workspace skeleton under `crates/`, GPL-3.0 `LICENSE`, CI (fmt, clippy, test)
- [x] Copy mapmanip core into `sleepydmm-map`
- [x] Corpus round-trip test plus `sleepydmm roundtrip <path>` CLI. Result: 351/351 Aurora maps
  byte-identical (see [Saving](#saving-and-keys) for what that needed).
- [x] Spike: load `aurorastation.dme` with dreammaker (`sleepydmm env-info`). Result: about 2.6 s
  in a release build, 37,588 types (2,834 areas, 511 turfs, 21,394 objs, 415 mobs), 128 parser
  diagnostics. Fast enough for a background thread with a progress indicator.
- [x] Spike: render the largest Aurora map in egui (`sleepydmm-app --map <dmm> --bench 4`, generated
  atlas, one cached mesh per 16×16 chunk, cloned and transformed each frame). Result on
  `sccv_horizon.dmm` (255×255×4): a whole z-level on screen is 146k quads at 48 fps (21 ms);
  1:1 zoom is about 1000 fps. egui is good enough. If zoomed-out speed matters later: skip
  small objects when zoomed out, or keep meshes on the GPU with a wgpu paint callback.

### Stage 1 — map core and CLI
- [ ] Ops, transactions, undo/redo, all tested
- [ ] Key assignment matching StrongDMM
- [ ] Tile-based map diff
- [ ] CLI: roundtrip, set-var, replace type, delete type, diff

### Stage 2 — environment
- [ ] Atom type tree and var resolution
- [ ] `.dmi` loading, icon frame selection, texture atlas
- [ ] `configs/aurora.toml` format and loading

### Stage 3 — viewer
- [ ] Four-panel layout, open environment, open maps in tabs
- [ ] Map rendering, pan/zoom, z-levels, hovered tile coordinates
- [ ] Visibility filters (hide areas, by type)

### Stage 4 — editing at StrongDMM parity
- [ ] Tools: add, fill, select, pick, delete, replace
- [ ] Right-click tile menu (per-atom actions, turf/area passthrough)
- [ ] Variables panel: instance vs prefab editing
- [ ] Prefabs panel, search (and search-and-replace)
- [ ] Copy/cut/paste/delete, move selection
- [ ] New map, resize map, save

### Stage 5 — polish
- [ ] Hotkeys, preferences, recent environments and maps
- [ ] Remaining StrongDMM features found by going through its source

### Stage 6 — beyond StrongDMM
- [ ] Select a non-rectangular room (flood fill bounded by walls)
- [ ] Auto floor decals on room edges
- [ ] Mapmanip preview, and editing submaps
- [ ] Map diff against a PR or branch
- [ ] Map-aware merge conflict resolution on a local branch
- [ ] Autopipe and autowire (start from Aurora's `rust/bapi/src/misc/autopipe.rs` and `autowire.rs`)
- [ ] Room generation

## Open questions

- Exact StrongDMM save semantics (key generation, cleaning unused keys, any var sanitising). Read its
  source before stage 1 key-assignment work.
- Contents of the codebase config beyond the obvious (walls, pipes, cables, decals). Grows with
  stage 6 features.
