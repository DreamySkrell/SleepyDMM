# SleepyDMM design

SleepyDMM is a map editor for Space Station 13 `.dmm` maps, written in Rust: open a codebase
(`.dme`), then edit its maps in tabs. Aurora is the primary target.

It started as a reimplementation of [StrongDMM](https://github.com/SpaiR/StrongDMM) and reached
parity with it in stage 4. From stage 5 on, the aim is a better editor, not a copy: StrongDMM is no
longer the reference for how things should work (its hotkeys stay, so mappers feel at home). The
remaining mentions of it below explain where we deliberately differ, or why a behaviour is what
mappers expect.

This document records decisions and their reasons, the architecture, and the roadmap.
Update it when a decision changes or a roadmap item is done.

## Goals

- **A better map editor than what exists.** Parity with StrongDMM was the first step (done);
  now polish, then new features (see [Roadmap](#roadmap)).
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
  `layer`, `plane`, `color`, `alpha`). Overlays and anything set in `Initialize()` are not shown,
  as in StrongDMM. The exception is [smoothing](#smoothing) (stage 14), which can be turned off: the
  joins are worked out from the code's smoothing vars, and what only `Initialize()` sets (a wall's
  material) comes from the config.
- **Generic multi-codebase design.** The code is codebase-agnostic where that is cheap, but
  codebase-specific behaviour is driven by config, and only Aurora's config is maintained.

## Key decisions

| Decision | Reason |
|---|---|
| Rust + egui/eframe | Simple immediate-mode UI. Move map rendering to a custom wgpu paint callback only if egui meshes prove too slow. |
| SpacemanDMM (git dependency) for parsing `.dm`, `.dmi` and `.dmm` | Mature and widely used. We do not write our own parsers. Pinned to the same rev as Aurora's `rust/bapi` (`6c5a751`) so both tools behave the same; bump on purpose. |
| Our own TGM writer (a port of SpacemanDMM's `save_tgm`) | SpacemanDMM's writer can't keep the key length, and its value formatting corrupts some maps. See [Saving](#saving-and-keys). |
| GPL-3.0 | SpacemanDMM and StrongDMM are GPL-3.0. |
| Map model = grid of tiles that remember their original key | Gives minimal diffs. Taken from Aurora's mapmanip (see below). |
| Every edit is a data value (`Op`) | One code path for UI, undo/redo, CLI, scripts and tests. |
| `Op` and `apply` live in `sleepydmm-map`; grid mutation is private to it | The compiler enforces that maps change only through ops. Undo history and tools stay in core. |
| Few primitive ops: `SetTile`, `Resize`, `SetGrid` | Finer edits (add a prefab, set a var) build a new prefab list and use `SetTile`. Fewer inverses to get wrong. |
| A tile's original key belongs to its location | As in mapmerge2. Edits never move or change it; resize keeps it for tiles that stay. |
| New keys come from a hash of the tile's contents | Spread out like mapmerge2's random keys (fewer merge collisions), but deterministic, and two branches adding the same contents pick the same key. |
| Selection is a set of tiles, not a rectangle | Selecting a room by its walls is then just a flood fill. |
| Map diffs compare tiles, not keys | Key numbering is irrelevant to what changed. |
| Codebase rules in config files; `configs/aurora.toml` is committed | Walls, pipe/cable types, decal types etc. differ per codebase. |

## Architecture

Cargo workspace, every crate under `crates/`:

```
crates/
  sleepydmm-map    Map model (TileGrid of Tiles), load/save via SpacemanDMM dmm-tools,
                   key handling, Ops/Transactions and apply, tile-based diff, type-path
                   filters. No UI and no codebase knowledge.
  sleepydmm-env    Loads a .dme with dreammaker: atom type tree, var lookup, render vars,
                   .dmi loading, frame selection, the CPU side of the texture atlas,
                   and the "can every map atom be drawn" check. Loads codebase config.
  sleepydmm-core   Editor state without UI: open maps (Document) with undo/redo, the panes
                   and views showing them (workspace, layout), the scratchpad, bulk edits by type,
                   selection, tools (place/fill/pick/delete...), the auto-tools, visibility
                   filters, building the per-tile draw list.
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
- `TileGrid`: a flat `Vec<Tile>` indexed by 1-based `Coord3` (matching in-game
  coordinates). Out-of-bounds coordinates return `None` rather than wrapping. Outside the crate it
  can be built (`new`, `from_fn`) but not changed.
- A tile's prefabs are kept in map order: movables, then the turf, then the area (`AtomKind`).
  mapmerge2 enforces this; edits keep the order
  (`insert_prefab`), but saving never re-sorts, so unchanged maps stay byte-identical.
- A tile never has an empty prefab list: SpacemanDMM reads `()` as one prefab with an empty path.
  `apply` rejects such edits and saving refuses such maps.
- `GridMap`: the grid plus what saving needs from the source file: key length, source dictionary,
  line ending and value spellings. `GridMap::from_file` loads through SpacemanDMM's `dmm::Map`,
  and makes an error of the broken files its parser lets through (no tiles, a key that has no
  dictionary entry).

### Saving and keys

Goal: no functional change, and the smallest possible diff.

Result: all 351 Aurora maps load and save **byte-identical**.

**Keys** (`assign_keys`). Matches Aurora's mapmerge2 (`tools/mapmerge2/mapmerge.py`, run by the
pre-commit hook), so saving here and running mapmerge2 agree. Each pass visits tiles in index order, so the result is deterministic:
1. A tile whose prefabs still match the source dictionary's entry for its key keeps that key.
   Duplicate dictionary entries (same prefabs under two keys) are kept as they are. (Keeping both is a
   smaller diff than keeping one.)
2. Otherwise, if its prefabs are already used under some key, or match any entry of the source
   dictionary, even one no tile uses any more, it reuses that key (the lowest one for duplicates).
   So swapping two tiles changes only two grid lines.
3. Otherwise it claims its location's original key if no one has it yet. So when the only tile using
   a key is edited, the key keeps its name and only its dictionary entry changes. This runs after
   pass 2 for all tiles, so new contents never take a key that old contents elsewhere still need.
4. Otherwise it gets a new key: a stable (FNV-1a) hash of its prefabs picks a starting key among the
   keys of the current length, then the next free one (`new_key_for`). mapmerge2 picks at
   random; the hash spreads keys the same way but is reproducible. If a developer has
   mapmerge2's pre-commit hook installed, it re-picks new keys at random anyway.
5. Keys no tile uses are dropped.

Mapmanip's original `to_dict_map` gave a key to the first tile in grid order that claimed it. If an
edited tile came first, every unchanged tile sharing that key got renamed. Steps 1–3 fix this.

**Sanitize** (`var_edit::sanitize`): before saving, the editor removes instance vars equal to their
type's value, as its own undo step, so it can be undone. On by default (File > Sanitize Variables on Save), because
Aurora's tests require sanitized maps. Vars whose type value isn't a constant, and types the
codebase lacks, are left alone. It changes none of the 351 Aurora maps, so they still save
byte-identical.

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

### Environment

- `dreammaker` parses the `.dme` into an object tree. This is slow (about 2.6 s for Aurora), so the
  UI runs it on a background thread (`Environment` is `Send`). dreammaker has no progress callback,
  so the UI can only show that it's busy.
- `Environment` wraps the `ObjectTree` rather than copying it: `TypeId`, `find(path)`, `parent`,
  `children` (sorted by name), `is_subtype`, `var_names`. The tree shown is the path tree; var
  values are inherited along `parent_type`, as in DM.
- Var lookup returns `VarValue::Value(&Constant)`, `NotConstant` (an expression the parser couldn't
  evaluate, e.g. a proc call) or `Missing`. `instance_var` takes the prefab's own var first, then its
  type's; an explicit `null` on the instance wins. A prefab whose type the codebase lacks has only
  its own vars.
- The default turf and area (for deleting turfs/areas, stage 4) come from `/world`'s `turf` and
  `area` vars, not from config.
- `RenderVars` (`render_vars(prefab)`): `icon`, `icon_state`, `dir`, offsets, `plane`, `layer`,
  `color` and `alpha`, the type-unknown flag and which of them were not constant. Not-constant vars
  read as unset. On all Aurora maps there are none.
- Icons: `IconCache` loads `.dmi` files on first use (paths relative to the `.dme`'s folder) with
  SpacemanDMM's `dmi` support, and remembers failures. Frame selection: the `icon_state`, else the `""` state, else the placeholder; `dir` in BYOND's
  order (S, N, E, W, SE, SW, NE, NW), with south for any dir the state lacks (1-dir states, a
  diagonal on a 4-dir state, no dir); always the first animation frame. A plain PNG is one frame.
- Atlas: `Atlas` packs sprites onto square pages (4096 px) on the CPU, on shelves, with a 1 px
  transparent gutter, and reports which region of which page changed. `SpriteAtlas` puts icons and
  atlas together, packs each frame once when first drawn, and has a 32×32 placeholder. The app only uploads changed regions (egui `set_partial`). Lazy loading is a must:
  Aurora has 2,116 `.dmi` files (66 MB of PNG), but all 351 maps together use 1,124 of them and fit
  on 3 pages; Horizon's first z-level needs 226 files and one page.
- `check_prefabs` resolves the sprite of every distinct prefab and reports unknown types, missing
  icons, missing states and non-constant render vars (`sleepydmm env-check`). On all 351 Aurora maps:
  41,860 distinct prefabs in 3.4 s, 99.6% drawn with their own sprite; the 172 placeholders are
  stale map data (4 door `.dmi` files that no longer exist, 56 missing states, mostly on
  `fake_object` decals) and 3 types that no longer exist.

### Codebase config

`configs/*.toml` are built into the program (`include_str!`). The one whose `dme` matches the
loaded `.dme`'s file name (case ignored) is used; a file can also be loaded explicitly to try
changes without rebuilding. Unknown keys are errors (typos don't silently do nothing), and so is a
`version` other than the one the build reads. A config has `version`, `name`, `dme`, the
`[[filters]]` presets of the filters panel, `[select_room]` (what bounds a room), `[autopipe]`,
`[autowire]`, `[autodecals]`, `[smoothing]`, `[door_paint]`, `[[pixel_offsets]]` and `[access]`
(the vars holding access lists, and the datum type and vars that give the ids their meaning: the
datums themselves are read from the code, `AccessIds`), `[lighting]` (see
[Lighting](#lighting)) and `[orient]` (see [Orientation](#orientation)); more sections are added
with the features that use them.

### Operations and undo

- Ops (`sleepydmm-map`, `edit.rs`): `SetTile { coord, prefabs }` (the tile keeps its original key),
  `Resize { size, fill }` (coordinates stay put; the map grows or shrinks at the top, right and last
  z-levels; new tiles get `fill`) and `SetGrid` (replace the whole grid; the inverse of a resize).
  Finer edits build a new prefab list and use `SetTile`.
- A `Transaction` is a list of ops. `GridMap::apply` checks every op first (bounds against the size
  each op will see, valid sizes, no empty tiles), so a failed transaction changes nothing. It returns
  the inverse transaction and what changed (tiles, or the whole map). Ops that change nothing are
  skipped and leave nothing in the inverse.
- `Document` (`sleepydmm-core`) is an open map with undo and redo stacks. `apply(name, tx)` is one
  undo step. For tools that edit while the mouse is dragged, `begin`, `edit`... and `commit` apply
  changes immediately but make one step of them (`cancel` reverts them), so a drag is
  one step. Each step has a state id, so `is_modified` knows when undo/redo returns to the saved
  state.
- Tools (place, fill, delete, move selection, paste...) are functions from (state, input) to a
  `Transaction`. The UI, CLI and tests all go through the same `apply`. Bulk edits by type
  (`sleepydmm_core::bulk`: set/remove var, replace type, delete type) are the first such tools.
- Map tools (`sleepydmm_core::tools`). The app reports a press,
  drags and a release with a `ToolInput` (hovered tile, mouse position, hovered atom, selected
  prefab and its icon state's dir count, Alt/Ctrl/Shift, the Aim Dir toggle, visibility, tile
  defaults, environment); `ToolState` edits the
  `Document` and returns what changed and what Pick picked. A stroke is one undo step. Add,
  Alt+Delete, moving the selection and Move edit as the mouse moves (`begin`/`edit`/`commit`),
  Add and Alt+Delete each tile once per stroke; Fill edits on release. Add with Shift places one
  obj or mob per click, moved by the mouse's distance from the tile's centre in pixels (Move's
  Shift nudges `pixel_x/y` too, so Shift means "by pixels" for both). Aiming (the toggle, or
  Ctrl), Add sets `dir` from where in the tile the mouse is: the nearest edge for 4 dirs, a 3×3
  grid for 8, whose centre keeps the prefab's dir; the type's default removes the var, and a
  whole stroke gets the dir aimed at when it began. If something else
  commits the document mid-stroke (undo, save), the stroke ends. `preview` says what to
  highlight.
- Tile edits (`tile_edit`) are pure functions on a tile's prefab list: `add_prefab`, `remove_atom`, `replace_atom`, `clear_visible` and `replace_visible` (hidden
  atoms stay), `move_atom`, `reset_atom` and `set_atom_var` (a value equal to the type's default
  removes the var).
- Select tool: dragging outside the selection makes a new rectangle;
  dragging inside moves the visible atoms of its tiles live, as one undo step, never past the map
  edge. Tiles left behind keep their hidden atoms (and get the default turf/area if they lose
  theirs); on the tiles it lands on, visible atoms are replaced and hidden ones stay. Each drag is
  worked out afresh from the map as it was at the press, so moving back undoes the move.
- The selection **floats**: it remembers what each of its tiles covered, and that
  comes back when it moves on, across several drags. A paste starts a floating selection of the
  pasted tiles. Any other change to the map (another tool, undo) ends the
  floating, checked with `Document::revision`, so a later move can't quietly undo other edits.
  Leaving the Select tool or Ctrl+D deselects. Undoing a move leaves the selection where it was
  moved to.
- Shaping the selection: Shift-drag adds a rectangle to it, Ctrl-drag takes one out (also when
  the drag starts inside it), from the selection as it was at the press; this ends the floating.
  The tile menu's Select Room and Select Area (`selection::select_room`, `select_area`) flood-fill
  four ways on one z-level: a room through tiles holding no boundary atom (the config's
  `[select_room]`: `stop` types minus `except` types, subtypes included, hidden atoms count), an
  area through tiles with the same area prefab. "With Walls" adds the ring of tiles around the
  fill, diagonals included, whatever they hold.
- Clipboard (`clipboard`): copy, cut and delete act on the selection while
  the Select tool has one, or else on the hovered tile (the last one hovered, when the mouse is on
  a menu). Copy keeps the visible atoms and what was visible; paste puts the block's bottom-left
  tile at the hovered tile, replaces atoms of the types visible at copy time, keeps the others,
  clips at the map edge, then selects the pasted tiles with the Select tool. One clipboard is
  shared by all tabs.
- Sharing tiles: copying also puts a text form of the tiles on the system clipboard, one line per
  tile (`(dx,dy) = (/obj/a{name = "x"},/turf/b)`), after a `hidden: /area, not /area/x` line if
  types were hidden. Pasting looks there first, so tiles sent over chat, or copied in another
  SleepyDMM, can be pasted; other lines around them are skipped. If it holds no tiles (other text,
  an image), the tiles copied or pasted last are used, so copying something else elsewhere doesn't
  lose them. Damaged tiles (cut short, or `\"` eaten by a chat's formatting) are an error rather
  than pasting older tiles. The atoms are read with SpacemanDMM's constant evaluator
  (`sleepydmm_map::parse_prefabs`), as DM has the same syntax for paths with vars.
- Move tool: drags one atom from tile to tile, placed as Add places it (a turf or area replaces
  the one it lands on). With Shift held it nudges `pixel_x`/`pixel_y` by the mouse movement in world pixels
  instead, from where Shift went down. It picks the atom.
- Tile menu (right click): coordinates, undo/redo, the
  clipboard actions, then every atom of the tile, hidden ones included, with its icon, `name` and
  path. Objs and mobs are listed topmost first (`menu_order`: the reverse of file order), then
  the turf and area; each obj and mob row has ▲▼ buttons that move it one place and leave the
  menu open (`can_move` greys out the ones that would change nothing). The menu's width is
  capped: long paths lose middle segments (`/obj/…/green/dark`), and hovering shows the whole
  label. Per atom: quick edit (Nudge X/Y for movables, a dir slider over the icon state's
  directions; dragging edits live and makes one undo step on release), Move to Top / Up / Down /
  to Bottom among the tile's objs and mobs, Select (pick), Go to Definition (as in the environment
  tree), Delete, Replace, Reset to Default. `tools::edit_atom`
  applies these. Quick edit is always shown and nudges `pixel_x/y`.
- An atom is referred to as `AtomRef` (tile, index in the tile, prefab); it is checked against the
  map before use, since any edit can make it stale.
- Type filters (`TypeFilter`) match a path exactly or with subtypes, comparing whole segments
  (a plain prefix match would let `/obj/item` match `/obj/itemx`).
- Deleting a turf or area needs a replacement (`--with` in the CLI). In the editor, a tile that loses its last turf or area gets `/world`'s `turf`/`area` (`TileDefaults`, DM's
  `/turf` and `/area` if unset). Tiles that had none to begin with don't get one, so an edit
  changes no more than it must.
- `Document::revision` counts map changes, so views (the prefab counts) know when to refresh.
  `Document::changes_since` says what changed since a revision (it remembers the last 256, else
  everything counts as changed), so each view redraws its own copy of the map whichever view or
  panel made the edit; nothing has to tell the views.
- Panes and views (`workspace`, `layout`): panes are arranged by one of six fixed layouts
  (`PaneLayout`): single, side by side, stacked, one left and two right, two left and one right,
  and a 2×2 grid. Panes can't be split any further. Each pane has tabs. A tab is a view of an open
  map; several panes can show one map, sharing its `Document` (so its undo history) while each
  view has its own camera, z-level, chunk cache, tool stroke, selection and focus. A new view of a
  map that is already open starts where another view of it looks. A map closes with its last view
  (only then is saving asked about). The layout alone says how many panes there are: a pane
  without tabs stays, and offers the same ways to open a map as its menu. Opening a map puts it in
  the focused pane.
- Layouts are picked from View > Layout or the pane menu (a ⏷ after each pane's tabs, which also
  lists the maps open elsewhere to show here too, and opens others in that pane); Ctrl+\ goes
  between a single pane and the last layout with several. A change closes no map: each pane's tabs
  go to a new pane so that as few panes as possible merge, and then as near to where they were on
  screen as possible (`PaneLayout::moves_to`). Merged panes keep one tab per map, the focused
  pane's view before others. Going from a single pane to several, the scratchpad goes in the
  first empty one (opened, or its tab moved there), unless it is the only tab; the focus stays.
- Closing a view (middle click on a pane's ⏷ or the empty tab bar right of it, or Close View in
  that menu) goes to the layout with one pane fewer, in which a neighbour takes its room
  (`PaneLayout::without`): from two panes to single, from three to side by side, and from the grid
  the closed pane's column becomes one. Its tabs follow those of that neighbour, which keeps
  showing what it did. The main pane can't be closed: when a layout is picked, the big one where
  there is one, else the first; it stays the main one as other views close. This isn't saved:
  at startup it is as if the layout had just been picked.
- Borders between panes (`Splits`) are one x and one y, as fractions of the space, shared by all
  layouts. A grid's borders run all the way across, so its columns and rows line up; dragging
  where they cross moves both. With two panes on one side, the horizontal border is only on that
  side. Double-clicking a border centres it, as does Window > Reset Layout. Panes are kept at
  least 200×150 points while there is room.
- Scratchpad (`scratchpad`): one map per codebase, for common prefabs and trial edits, at
  `scratchpads/<name>.dmm` in the app's data folder (`%APPDATA%\SleepyDMM\data`). A codebase with
  a config is named by it, so all its checkouts share one; any other by its `.dme`'s name and a
  hash of its path. A missing file is made as a new 64×64 map; it is an ordinary map from then on
  (Map > Resize works). It saves itself once left unchanged for a second with no stroke in
  progress, and before it or the environment or app is closed, writing a second file and renaming
  it over the first; closing it asks nothing unless that fails. It is never sanitized and not
  listed under recent maps: the codebase may have changed since (another branch), and atoms of
  types it lacks keep their vars and are drawn as placeholders, as on any map. A file that can't
  be read is reported and left as it is. Save As turns the open tab into an ordinary map at the
  new path. Two running editors don't merge their scratchpads: the last to save wins.
- Variables panel (`var_edit`): instance mode edits the picked atom
  (`edit_instance`), prefab mode replaces every copy of the prefab **on the current map**
  (`edit_prefab`). Each edit is one undo
  step and selects the new prefab. A prefab-mode edit of a prefab the map doesn't use just makes
  the new prefab, which is how a custom prefab is made to place. Values are typed as in a map
  (`parse_var_text`: empty is `null`, an unclosed string or list is closed), a value
  equal to the type's default removes the var, and a reset button removes it. `const`/`static`
  vars are read-only and BYOND's own vars (`loc`, `type`, `x`...) are left out.
  The picked atom is followed through edits to its tile (`AtomRef::find_again`); if it is gone,
  or another map is current, the panel drops back to prefab mode.
- Var inputs (`var_input`): beside their text box, `dir` has previous/next buttons (clockwise) and
  a list of the icon state's dirs, `color` (holding a hex colour or nothing) a swatch with a
  picker, `pixel_x`/`pixel_y` a handle to drag, a pixel per point, and the text vars `name` and
  `desc` a toggle between typing text (no quotes) and typing as written. A picked colour is
  written `"#rrggbb"`, keeping any alpha digits. The picker and the drag edit the map as they go
  (`LiveEdit`) and make one undo step when the picker closes or the mouse is let go of, none if
  the value ends where it began. In prefab mode the copies are chosen at the start, so a value
  passing through that of another prefab doesn't pick up its copies. Anything else that commits
  the map (undo, save, a tool) ends the live edit.
- Prefabs made in the editor that no map uses yet (edited in prefab mode, generated) are kept for
  the session, so the prefabs list still shows them.
- Prefabs menu (`prefabs`): New starts a copy whose prefab-mode edits make a new prefab and leave
  the map alone; Delete removes every
  copy from the current map (`delete_prefab`, defaults put back for turfs and areas); Generate Icon
  States and Generate Directions add a prefab per state of the icon (movement states left out) or
  per direction of the state (4 or 8), except the one it has; Copy Type; Search by Type or Prefab.
- Search (`search`): by type and var, or by prefab (from the menus). The type is typed or comes
  from the prefabs, tile and environment tree menus, and matches exactly, with its subtypes or
  only its subtypes (paths compared by segment); no type means every atom. The var test is one var
  name with an optional value (is / is not): against the atom's value, set on the map or inherited
  from its type, or only against values set on the map. Without a value, any atom that has the var
  there matches. Values compare as parsed, so spacing doesn't matter and every `null` is the same;
  list order does matter. "Search for This Var" (right click a name in the variables panel) looks
  for atoms of any type with the shown prefab's value. Results are atoms in coordinate order,
  found again whenever the
  map, tab or selection changes. Each can be jumped to (the tile flashes), selected (picked into
  instance mode), deleted or replaced with the selected prefab; Delete All and Replace All are one
  undo step (`delete_found`, `replace_found`, several atoms per tile at once). F3 / Shift+F3 step
  through them. "In selection" limits them to the Select tool's tiles, "In focus" to the tiles in
  focus (both ticked: tiles both selected and in focus). "By area" groups them by the area on
  their tile and "By type" by their type, both together by type within each area (`group`); at
  each level the group with the most results comes first. Groups fold, and F3 follows the grouped
  order, unfolding the groups it lands in. Each group has a checkbox; unticking leaves its results
  (there only: a type within an area, or a whole area) out of Delete All, Replace All, the var
  edits, F3 and the map filter (`Excluded`; forgotten with a new search, tab or grouping). "Edit
  Var" sets or resets one var on all results as one undo step (`change_found`): a type's default
  removes the var, and setting skips atoms whose type lacks it or declares it const or static.
- Replace Base Type (`rebase`): every atom at or under a base type, in the selection or on the
  whole map (hidden atoms too), moves to the same subpath of a new base, keeping its vars, as one
  undo step (`replace_base`). Offered as new bases (`candidates`) are only types that have every
  subpath found there, as atoms of the same kind; the old base's siblings come first. The dialog
  opens from the environment tree, prefabs menu or tile menu; the base can be any segment of the
  path it was opened from. It follows the current map and selection while open, but keeps its
  scope: with "Selection" and nothing selected, it replaces nothing.
- New map and resize (`map_size`): File > New Map opens an untitled tab (Save asks where),
  Map > Resize, or the size fields in a pane's ⏷ menu, is one undo step (`Op::Resize`, plus
  `SetTile`s where z-levels differ). A new map gets `/world`'s turf and area; tiles gained by
  resizing get the turf and area of the bottom right corner of their z-level (new z-levels, of
  the last old one), `/world`'s for either the corner lacks. The corner is a guess at what lies
  outside the map, and usually right: maps tend to be bordered by space or rock.

### Autopipe and autowire

Core in `sleepydmm_core::autoconnect`, ported from Aurora's `rust/bapi/src/misc/`. A mapper lays
**markers** and a run replaces each with what joins its neighbours: a 4-way manifold becomes a
straight pipe, bend or three-way manifold; an `autowire` cable becomes straight, corner, junction
or (at a dead end) knot cables. The tools make maps; they don't set out to fix old mistakes in
them.

- Scope: the selection or the whole map (all z-levels). Only markers in scope change, but all
  their neighbours are read, hidden ones too. Markers the view hides (type filters, atom filter)
  are left alone and counted: the mapper couldn't see what happened to them. One run is one undo
  step, and neighbours are judged as the map was before it.
- Pipes connect as in game: both sides have a port facing the other and their `connect_types`
  share a bit, so universal adapters, pumps, valves, vents, tanks and z-pipes count. `dir` and
  `connect_types` come from the environment, type defaults included; which sides each type is open
  on is `[autopipe.ports]` in the config, since game code sets it at runtime.
- The one exception: a marker joins 4-ways of its own family only, so marked runs of different
  colours can lie side by side.
- A marker with all four sides connected stays, so a real 4-way is safe; with one it becomes a
  straight pipe, which a later run can connect beyond; with none it stays and is reported. On
  Aurora's maps, 28 existing 4-ways are not connected on all sides and would be rewritten by a
  whole-map run.
- A marker's pipe takes the place of its family's other pipes on the tile (either variant, further
  markers included) whose sides it covers: typically the straight pipe a 4-way was dropped on to
  branch off. One that shares some sides but has others too stays and is reported, as removing it
  could lose a branch. Tiles without a marker are left alone.
- Cables: a cable's ends are its `icon_state` (`"d1-d2"`), and cables belong together if their
  `color` vars match. The new types are found by `icon_state` among those beside the marker's
  (`green/straight/...` beside `green/autowire`), so no naming scheme is built in. A cable the
  tile already has isn't laid twice. A marker under an APC (`[autowire]` `apcs`) that has no knot
  also puts one there, sharing an end with its cables: the knot is what connects the APC. One knot
  of any colour is enough, and two colours' knots would connect their cables. Knots under other
  machinery (terminals, SMESes) are up to the mapper.
- **Routing** (`autoconnect::route`, an option of the Autopipe window, off by default) lays new
  pipes joining the vents, scrubbers and open pipe ends of the selection, one network per family.
  It does the common, tedious case and no clever pipe setups.
  - Only on a selection, and the new pipes stay on its tiles. Which devices belong to which family
    is `[[autopipe.route.devices]]` (their `connect_types` don't tell: a vent takes generic pipes
    too). Other families are left alone.
  - Autopipe runs first, so the mapper's markers are pipes before routes are sought; the whole
    run is one undo step.
  - Devices are never moved or turned, and pipes never removed. An open side (a device's or a pipe
    end's) must be connected through that side; a pipe end leading off the selection is left. A
    network without one (an unbroken main, a lone marker) may be joined anywhere, the pipe there
    becoming a manifold. A network with open ends is joined only at them. Everything of a family
    in the selection ends up as one network; unbroken mains alone are left as they are.
  - Tiles holding anything that shares a connect bit with the family are in the way. Other
    families may share a tile, running the same way or crossing.
  - Costs come from the turf (`[autopipe.route]`: Aurora's plating 1, anything else 5). Tiles
    with an `avoid` type (walls, window spawners) are crossed only if there is no other way, and
    as few as can be. Of equally cheap routes the one with fewer bends wins.
  - The tree is grown greedily to whatever is cheapest to reach next (from each starting point in
    turn when there are few), so it is short but not provably the shortest.
  - Rather than laying markers and letting autopipe shape them, each pipe's shape comes from the
    route: markers join all their neighbouring markers, so branches side by side would form
    ladders.
  - The new pipes are `hidden` or `visible` as the family pipes in the selection are; if they
    don't tell (none, or both), the window asks.
  - Before Run, the map outlines what will be connected, with an arrow out of each open side (red
    if it can't be), and shows the new pipes see-through. It isn't worked out during a drag.
  - Not in the CLI, which has no selections.
- **Cable routing** (`autoconnect::wire_route`, "Route new cables" in the Autowire window) works as
  pipe routing does, with the same search (`autoconnect::network`), costs of its own
  (`[autowire.route]`) and these differences:
  - One colour a run: that of the selected cables if they all have one, else the window asks. The
    colour ticks are about markers only.
  - An APC without a knot that has a cable of the colour on its tile, or beside it pointing at it,
    gets a knot there (with a cable to each further side pointed from). Any other is reached from
    whichever side is cheapest, and the route ends there in a knot.
  - A loose end is a cable end pointing at a selected tile where no cable of any colour points
    back, a knot's included. A network with none is joined anywhere, by a new cable sharing an end
    with one of its own; cables are never changed or removed.
  - In game cables connect whatever their colour, so networks are followed through every colour,
    and a new cable may cross other colours but never shares an end with one or points at one's.
  - A step from one APC straight to the next is taken only if there is no other way, or nothing
    else to join: both knots would be used up.
  - Diagonal and up/down ends are neither extended nor connected.
  - On a whole z-level it can take a second or two, and one loose end makes it join every separate
    grid of the colour: it is meant for rooms and departments.
- Each tool has a window of its own (Tools menu; the tile menu opens it set to the selection):
  scope (selection or whole map), checkboxes of the pipe families and marker variants, or of the
  cable colours, Run, and under it what the last run replaced and left to check, with the places to
  jump to. It stays open between runs. Unticked markers are left alone but still joined to. The
  choices come from the config and codebase and last until the environment is closed; they aren't
  saved. The CLI has `autopipe` and `autowire` (`--dme`, `--dry-run`), for every kind.
- Focus on Selection and running on the selection need a selection of more than one tile; in the
  tile menu, one that holds the right-clicked tile.

### Map diff

`diff_maps` compares two maps tile by tile, keys ignored, including tiles that exist in only one map
after a resize. On each tile, equal prefabs are matched first, then the rest are paired by path as
var changes, and anything left is added or removed; a tile with the same prefabs in another order
is reported as reordered. `diff_tiles` is the quick check of which shared tiles differ.

### Rendering

- `sleepydmm-core` produces a draw list per tile: sprite, offset, color/alpha, and sort key. It is
  pure data and can be tested.
- Draw order (`RenderVars::draw_order`): plane, then
  layer (with BYOND's special offsets above 5000 removed), then objs above mobs above the rest. Ties
  keep tile order (rows from the top, so southern atoms cover northern ones) and map order.
  They are compared in turn, not added up into one number (StrongDMM's sum makes an obj at layer 3
  tie a turf at 3.1).
- Placement: a sprite's bottom-left is at the tile's bottom-left (icons bigger than
  32×32 grow up and right), moved by `pixel_x + pixel_w + step_x` and `pixel_y + pixel_z + step_y`.
- Colour: `color` (`#rgb`, `#rrggbb`, DM's named colours; colour matrices are ignored) tints the
  sprite and `alpha` sets its opacity (always, also without `color`).
- `sleepydmm-app` turns chunk quads into egui meshes using the texture atlas, cached per chunk
  version, and adds them to a map layer transformed by `set_transform_layer`. Sprites reach into
  neighbouring chunks, so chunks aren't painted one after another: a chunk has a mesh per draw
  order (and atlas page), and those of all chunks in view are painted by draw order. Ties go chunk
  by chunk, rows from the top.
- The hovered atom (`AtomHit` carries its quad) is drawn again over itself, multiplied by a
  half-opaque green (Pick, Replace, Move) or red (Delete), inside its outline.
- Ghost: `Preview::ghost` lists the tiles where Add or Fill would place the selected prefab (the
  hovered tile; Fill's rectangle, or its border with Ctrl, while dragging; none if its type is
  hidden). `ghost_quads` places the prefab on them as `build_chunk` places atoms (`place_quad`),
  only those in view, and the app draws them at 60% opacity.
- Each quad remembers its atom (tile and index). The atom under the mouse (`ChunkCache::atom_at`)
  is the last quad in draw order, in the chunks as last drawn, whose
  sprite pixel under the mouse isn't transparent (read from the CPU copy of the atlas). Hidden
  atoms aren't drawn, so they can't be hit. Only the current z-level is hit.
- The selection is drawn as row runs (filled) plus its border edges (`Selection::runs`,
  `border`), so a whole-map selection is a few hundred shapes, not 65,000.
- Visibility filters hide by type path, e.g. all `/area`. They are a view setting and never change the
  map.
  One filter for the whole app; hiding a type hides its subtypes.
  Rules are stored only for toggled paths, and a lookup walks up the path to the nearest rule.
- Focus (per tab): Focus on Selection (View menu, tile menu) keeps the selected tiles; the map
  outside them is drawn under a dark overlay (`Selection::outside_runs`, cached per map size),
  and other z-levels entirely. The tools (`ToolState::set_focus`), paste, delete and Move change
  only tiles in focus: what would land outside is dropped, and an atom isn't moved out. Picking,
  selecting and the tile menu work as without it. The status bar shows the tiles in focus;
  clicking that clears it.
- Atom filter (`AtomFilter`): hides single atoms by place (tile, index), on top of the type
  filters. The search panel's "Show only found" hides the objs and mobs it didn't find (turfs and
  areas as the type filters say), "Hide found" hides what it found. It is set on the current tab
  only and follows the results as they are found again; `ChunkCache::set_atom_filter` rebuilds
  only the chunks of atoms whose hiding changed (all of them when "only found" goes on or off).
- Screenshots (`screenshot`, from a pane's ⏷ menu) are composited on the CPU from the atlas, at
  32 pixels a tile whatever the zoom, on black: the view's z-level (and those below with multi-Z)
  as the type filters and the atom filter show it, without overlays or the focus's dimming. Draw
  order is sorted over the whole level. With "Screenshot Selection
  Only" (saved between runs) the picture is the map cut along the selected tiles: their bounding
  rectangle on their z-level, black outside them, so a sprite reaching in from a neighbour shows
  and one reaching out is cut. "Half Resolution Screenshot" averages the picture down to 16
  pixels a tile, for huge ones. Finished pictures over 2^28 pixels (512×512 tiles) are refused.
- Z-levels of a screenshot (a choice in the same menu, saved between runs): the current one (with
  those below if Multi-Z is on), or all from the first up to it, each in a panel of its own:
  Separate draws each level alone, Stacked over those below it, whatever Multi-Z says. Panels are a
  tile apart on dark grey: in a row from the left if the pictured rectangle is no wider than tall,
  otherwise in a column from the bottom. With Selection Only, "current" is the selection's level
  and its shape is cut out of each. Types in the config's `[screenshot] blank` (Aurora:
  `/turf/template_noop`) aren't drawn, so they are background, or show the levels below. Panels
  are drawn in bands, so half resolution takes little memory beyond the finished picture's.
- Map comments in screenshots: each panel writes those of its own level (as the view writes only
  the level on show), with Selection Only only those on selected tiles, over the cut. They look as
  in the view: `comment_text` draws them with `ab_glyph` in egui's own font (Ubuntu Light, from
  `epaint_default_fonts`, whose version follows egui's) at egui's sizes, and the colours, box and
  margin are constants in `doc_comments` that the view uses too. Half resolution halves them with
  the rest. Levels drawn below another (multi-Z, Stacked) leave out their comments' sprites, in
  screenshots and in the view (whose chunk meshes keep a copy without them, made when needed).
- Chunks (16×16 tiles) are built lazily, only near the view and within a time budget per frame; a
  dirty chunk keeps its old quads until rebuilt, so the view never flashes. Edits dirty the chunks
  of the tiles in `Changes`; a visibility change dirties all of them.

### Smoothing

View > Draw as in Game (on by default, saved between runs) draws walls, window frames, full
windows and grilles as the game smooths them (Aurora's `code/__HELPERS/icon_smoothing.dm`,
`cardinal_smooth`), tables joined as the game joins them, airlocks in their paint colours, and
lights at the offsets the game gives them.
Only cardinal smoothing: the diagonal kind is unused on modern maps.

- What smooths is read from the code: a type of the config's `[smoothing] types` (with subtypes)
  whose `smoothing_flags` has the exact or subtypes bit (bits in the config). It joins a neighbour
  tile holding a type of its `canSmoothWith` (subtypes too with the subtypes bit; its own type if
  null; turfs only with the `only_turfs` hint), objs and mobs only if `anchored`. A diagonal
  counts only if both sides beside it do; with the border bit the map's edge counts.
- The four corner states (`1-i`... `4-f`) are picked from that mask and composited on the CPU
  (`SpriteAtlas::composite`) into one sprite per distinct set, so a wall is still one quad:
  hit-testing, ghosts and screenshots work unchanged. A type whose icon has no `1-i` state is drawn
  as it is.
- Walls get their real icon in `Initialize()` from a material. The config's
  `[[smoothing.materials]]` says which (longest type path wins), as Aurora's `Initialize()` procs
  do, and the material's vars are read from the code: `wall_icon` (if not null) replaces the icon,
  `wall_colour` is the colour unless the atom has its own, and a reinforcing material adds its
  overlay under the corners (`reinf_icon` in `reinf_masks`, tinted `icon_colour`, or its own
  corners from `multipart_reinf_icon`). `smooth_with` replaces `canSmoothWith` for walls whose
  `Initialize()` sets it.
- Windows and frames blend into walls (`handle_blending`): a corner with a turf of
  `can_blend_with` beside it gets the `blend_overlay` suffix (`-nwall-nwin` and the like where
  both sides join), and `attach_overlay` adds `{dir}_attach` and `{nn}_attach` states under the
  corners. Names are built as in game even where the icon lacks the state; missing states are
  skipped.
- Window spawners (`[[smoothing.spawners]]`) are drawn as what they spawn when their `when` var is
  true (`single_window`; quarter-window spawners are drawn as themselves). Each part's path comes
  from a var (`frame_path`, `grille_path`, `window_path`), only if its own `when` var is true, in
  the colour of the first of its `color` vars that is set, else its type's, with its type's alpha.
  The parts are composited into one sprite drawn at the topmost part's draw order, and their
  neighbours join them as if the parts were on the tile. Firedoors they spawn are not drawn.
- Tables (`[smoothing.tables]`) join their own way (Aurora's table `update_connections()` and
  `update_icon()`): to any of the eight tables around them of the same material (`table_mat`, a
  material type or `name`) and also unflipped, unless a window is in the way. A window whose dir
  is diagonal fills its tile; others close the side they face, and the diagonals beside it.
  Windows on the map count, as do those spawners spawn: a full one's parts, and a quarter-window
  spawner's window on each side without another spawner (`quarter`). Each quarter is a corner
  state `0`–`7` drawn from one direction's frame (`Layer::dir`): the material's `table_icon`, or
  the tables' icon in its `icon_colour`, with the material's reinforced state if it has one; then
  the reinforcing material's corners and the carpet's. The atom's own colour, which only colours
  the preview, isn't drawn. Flipped tables and racks (`flipped` not 0) are drawn as they are.
- Doors (`[door_paint]`) are drawn as `set_airlock_overlays()` draws them: their icon's closed or
  open state (by `density`), then overlays from icon vars (`frame_color_file`...) tinted with
  colour vars (`door_frame_color`...), each drawn only when its `when` vars are set and its
  `unless` vars aren't; `"none"` counts as unset. Paint markers on the tile (`door_paint`) set
  those vars first, the most specific rule deciding each. All airlocks are drawn this way, since
  maps also set the colour vars directly; one whose icon lacks the state is drawn as it is.
- Some types get their pixel offsets from their `dir` in `Initialize()` (Aurora's
  `set_pixel_offsets()`), whatever the map says: `[[pixel_offsets]]` gives them by dir name, the
  rule of the longest type path applying, and a dir it doesn't name (or a rule without offsets,
  as for floor lights) keeps the atom's own. Aurora's config has lights; other wall-mounted
  machines (APCs, alarms, cameras...) set theirs the same way and can be added there.
- Looks are cached by prefab and the layers they are made of (`LookCache::look_at`). Chunk
  building passes each atom's tile; an edit marks the chunks of the tiles within two of it out of
  date too (a quarter-window spawner's windows depend on its own neighbours), and turning
  smoothing on or off changes `LookCache::generation`, which redraws every chunk
  (`ChunkCache::sync_looks`).
- Neighbours hidden by visibility filters still count, as in game.
- On all Aurora maps, 89 wall, window and spawner types are smoothed. The rest don't smooth in
  game either: no smoothing flags (the hand-drawn `shuttle/unique` walls and windows), materials
  without a wall icon (gold, diamond, phoron, cloth), which leave the preview icon, or quarter
  window spawners. All tables and airlocks on them are drawn as in game but flipped tables,
  racks, and a few centcom airlocks whose `icon` is set to an old icon without a `closed` state.
  A `/obj/structure/table/steel` is plastic (`table_mat`), so in game, and here, it is a grey
  "solid" table, not the steel table of its preview.

### Lighting

View > Lighting (off by default, saved between runs) draws the map as dark or lit as it would be
in game, so a mapper sees whether a room has enough light, or none at all. Core in
`view::Lighting`; the rules in the codebase config's `[lighting]`. It models Aurora's static
lighting (`code/modules/lighting/lighting_static/`) from what atoms have when they are made.
Nothing that happens later is modelled: power, bulbs that break at random, emergency and alert
colours. Hybrid and movable lights, emissives and light between z-levels aren't either.

- Lights: light fixtures (`[[lighting.fixtures]]`) light from their own vars (`brightness_*`),
  only with a working bulb (`status`). Those with `randomize_color` take a colour from their area's
  `area_lighting`, picked by their place, so it is the same every time. Night mode, from the
  fixture's `nightmode` or the area's `starts_with_nightmode`, uses the `night_brightness_*` vars.
  Any other atom (but areas) of the static light system lights from `light_range`, `light_power`
  and `light_color` if range and power aren't 0, as at init. A range under 1.4 is raised to it.
- Starlight (`[lighting.starlight]`): turfs in areas with `needs_starlight`, and space next to a
  `/turf/simulated`, light up with the default sector's starlight. Sectors differ in game.
- Where from: offset 16 pixels or more (with `[[pixel_offsets]]` applied, whatever Draw as in
  Game says), a light shines from the next tile that way, as wall lights do. It still sees from
  its own tile.
- What it reaches: the tiles its tile sees within `ceil(range)` (a square). Recursive
  shadowcasting stands in for BYOND's `view()`, so a few corners differ. A tile is opaque if any
  atom on it (not the area) has `opacity`. Opaque tiles are seen but block, and only the corners
  of clear tiles take light.
- How much: each corner gets `power × colour × (1 − clamp(d / (range + 1)))`, with
  `d = dx + dy + 0.4 |dx − dy|`, at least 1, from the light's tile. Corners sum (in fixed point,
  so taking a light away restores exactly what was there). If the brightest channel is over 1,
  all three are scaled down by it, then rounded to 1/64.
- A tile gets its corners' light, blended, if its area has `static_lighting`, plus its area's
  base light (`base_lighting_color` at `base_lighting_alpha`), clamped to 1. Space is fully lit
  that way.
- Drawing: each quad's corners are multiplied by the light at that point, sampled for the tile its
  atom is on (`Lighting::light_at`). So no special blending is needed, and egui's vertex colours
  do it. Atoms on `LIGHTING_PLANE` or above stay unlit. Sprites bigger than a tile get only four
  samples. The status bar shows the light of the tile under the mouse.
- Each z-level is worked out when first drawn (30 to 100 ms for a Horizon deck), then kept up to
  date edit by edit. Lights on the changed tiles are redone, and so are lights that see a tile
  whose opacity changed. With starlight, so is the ring of tiles around each change. Each chunk
  has a light version, and a chunk's meshes are rebuilt when it or its light changes. The quads
  aren't rebuilt.
- Not lit: the mapmanip preview, screenshots, ghosts and highlights.

### UI layout

- **Left:** environment tree of atom types, with a filter box and visibility toggles. Filtering
  prunes the tree to matching types and their ancestors, expanded but collapsible, matches drawn
  bright and the ancestors greyed out (View > Grey Out Unmatched Types). The box has a clear button. Right click
  on a type: Find on Map (search by type), Find with Subtypes, Replace Base Type, Copy Type, Go to Definition
  (VS Code, `code.cmd -g file:line`, at the first place the code declares the type: `Environment::definition`).
- **Centre:** a toolbar (tools) over one to four panes, each with its map tabs, the map view,
  z-level controls, a status bar (hovered coordinates) and a right-click tile menu. Any click in
  a pane focuses it (marked by a line under its tabs) and then does what it does there. The
  focused pane is what the panels, menus and shortcuts act on; copy, cut, paste, delete and
  deselect from the keyboard go to the pane under the mouse, which takes the focus. The search's
  map filter applies to every view of the focused map. Holding Space pans as the middle mouse
  button does, without a click. Holding S switches to Pick until it is released
  (`tools::ToolChoice`), so a mapper can pick an atom and go straight back to Add or Fill; 5
  switches to Pick for good.
- **Pane menu** (the ⏷ after its tabs): maps open elsewhere, ways to open others, the shown map's
  size and screenshots, Close View and the layouts. It stays open until something is chosen or
  clicked outside it, so sizes can be typed. A pane without a map shows the maps open elsewhere,
  the ways to open others and the environment's recent maps that aren't open.
- **Without an environment** the centre offers Open, the recent environments, and the recent maps
  whose environment is among them (`Settings::env_of`: the innermost folder holding the map, else
  the most recently used).
- **Bottom left:** the filters panel (resizable, scrolls; `filters.rs`): Areas, Turfs, Objects,
  Mobs, a line, then the codebase config's `[[filters]]` (Aurora: Pipes, Wires, Map Effects,
  Floor Decals), as plain clickable text (no button look: an eye and normal text while shown,
  greyed out while hidden). A click hides or shows all their types (`Visibility::toggle_all`); right click: Show Only This, Show Only
  This Among Objects (other objs and mobs hidden, turfs shown as a click on Turfs would, areas
  untouched; `Visibility::show_only`), Show All (all but areas: `Visibility::show_all_except`) and Show All
  (incl. Areas). Areas start hidden: they are usually placed last, and most mapping is objects,
  then turfs and mobs. The View menu has the same two Show Alls.
- **Top right:** prefabs (variants of the selected type), search, and the tile inspector (Tile:
  the tile last chosen with Inspect in the tile menu). Prefabs are listed by where
  they are used: the plain type, then those on the current map (most used first),
  a line, then those only on other open maps or on none.
- **Bottom right:** variables of the selected instance or prefab. Its toggles (pins first,
  modified first, types, pins, tmp/const/static) have no hotkeys (Ctrl+1..4 are the visibility
  filters). With pins first (the default), pinned vars are listed first whatever the toggles and
  the type filter say (the name filter applies), and those the type and instance lack come last
  among them, greyed out; without it, pinned vars stay in their place (still listed if tmp). With
  modified first, the vars set on the instance or prefab come next in a section of their own.
  The rest come last, under "Unmodified" ("Other" without modified first), grouped by type if
  asked; "Hide unmodified" leaves them out (pinned vars stay). Sections are titled in bold, with
  a gap before each, a bigger one before the last.

### Mapmanip

Aurora's mapmanip (in `rust/bapi`) changes a map as it loads. The map `x.dmm` is manipulated when
`x.jsonc` sits next to it: a list of manipulations, run in order. The one that matters is
`SubmapExtractInsert`: every insert marker in the map (of the configured type) gets a submap of the
configured size, picked at random from the extract markers in a submaps `.dmm`, honouring `weight`,
`singleton_id` and `submaps_can_repeat`. The insert marker's `dir` says which corner or edge it is
on. Submap tiles with `/turf/template_noop` or `/area/template_noop` keep the map's turf or area,
and a noop turf adds the submap's atoms to the tile's instead of replacing them. Inserted submaps
can hold insert markers of their own, which later manipulations fill in.

- **Copied, not depended on, and kept apart.** bapi is built only as a `cdylib` with `byondapi`,
  so Cargo can't link it as a library. Its `mapmanip` folder is copied whole into the
  `sleepydmm-mapmanip` crate, as close to upstream as possible so it can be copied again when it
  changes: every change is marked `// sleepydmm:` and calls that crate's `hooks.rs`, and fmt and
  clippy leave the copy alone. `crates/sleepydmm-mapmanip/UPSTREAM.md` says which Aurora commit it
  is and how to update it. Everything else (converting maps, checks, the app) is ours, in
  `core::mapmanip`.
- **Repeatable.** bapi picks with `thread_rng` and takes candidates from a `HashMap`. The hooks give
  it a seeded generator and the candidates in coordinate order, so a seed always gives the same
  result (though not what the game would roll), and tests can check exact results. Hooks also pin
  variants to insert points, give open maps (with unsaved edits) in place of submaps files, and
  record each submap inserted.
- **A result, not an edit.** A run builds a new map; it is never applied to the document, so it
  needs no ops or undo. Unchanged tiles keep the source map's keys, so a saved result
  (`x.mapmanipout.dmm`, from the CLI) differs only where submaps went.
- **Checks** find what a run can't, or finds late: misspelt marker types (a typo silently does
  nothing in game), insert markers on no map, no submaps for a marker, submaps off the edge of
  their file or with a tile lacking a turf or area, insert regions off the map. Too few submaps
  for the insert points is left to runs: earlier submaps cover insert markers and bring others.
- **The preview is drawn over the map.** The window runs the config on a worker thread (half a
  second for the largest of Aurora's) and every view of the map draws the result in place of the
  map, with a yellow outline and label around each inserted submap. While it is shown the map is
  locked (`Document::set_lock`): edits, undo and redo are refused with a message. The preview is
  run again when the seed, the pins, the config file or an open submaps file changes.
  `RandomOrientation` is left out of previews (it can't be drawn over the map); the CLI runs it.

### Saved settings

eframe's storage (`persistence` feature; a RON file in the user's app data folder) keeps window
and panel sizes, and our `Settings` (`sleepydmm-app/src/settings.rs`): recent environments and
maps (newest first: 10 environments and 30 maps). Those maps under the environment's folder are
listed by File > Recent Maps (the newest 10) and, all of them, in a collapsible section of the Open
Available Map window, above the list of all maps; typing a filter there searches all maps and hides
the section. It also keeps whether to reopen the last session at startup (on by default: the last
environment and the maps open at exit, pane by pane, when no `--dme` is given), the pane
layout and where its borders are, sanitize, multi-z, Draw as in Game, Lighting,
tree checkbox mode, search grouping, the variables panel's options, pins and divider, text sizes,
and the layout salt.
Every field has a default, so files from other builds still load. Visibility filters are not
saved: the app always starts showing everything but areas. Filters, pins and view options outlive
an environment change. A `--bench` run saves nothing.

### Autodecals
Core in `autodecal`, tested. A tile has four quarters, named by the `dir` of the corner decal that
paints it (NW 1, NE 4, SE 2, SW 8); a pattern gives quarters to colours, and each colour's become
the fewest decals (base type for one or a side, `diagonal` for opposite ones, `full` for three).
- Borders are the quarters along the selection's edge, including the corner quarter at the bend of
  an L. Whatever isn't selected is outside: walls and doors get no special treatment, and neither
  do odd selections.
- Two colours: borders and checkerboard put NW/SE and NE/SW quarters in different colours, except
  that two-colour checkerboards paint one diagonal only (A on top).
- Replacing (the default) removes all corner decals from the selected tiles, but not hidden ones.
  New decals take their place, or go first on the tile, under other decals.
- The types are in the codebase config (`[autodecals]`). A colour is a type under the base with
  both subtypes; the base's own `color` var isn't offered.
- The preview draws the changed tiles anew over the map, so removed decals don't show through.
- Door markings (an option, in one colour; `[autodecals.doors]`): the hatch on each selected
  door's tile (its dir from the door's, by a config table, as the sprite lies across), an outline
  on each selected non-door tile the door opens onto (dir: the side the door is on), and outline
  segments on the half sides along the walls beside the door: on the outline's tile where the
  outside is beside it, else on the next tile's side facing the door's wall. Corner decals keep
  off door tiles, the door side of outlines and the quarters under segments. Replacing removes
  old markings too, so a second run changes nothing.

### Orientation
Rotating and mirroring (`sleepydmm_core::orient`), reusable by anything that needs to turn map
content (later: room and airlock generation). The aim is that most atoms come out right and the
rest are listed to fix by hand; it doesn't have to be perfect.
- `Orientation` is one of the eight ways to turn or flip a square (a left-right mirror, then 0–3
  clockwise quarter turns). It combines and inverts, and turns dirs, pixel vectors and the cells
  of a box. BYOND dirs that aren't a direction (0, north and south together, up and down) stay.
- `Reorienter` turns an atom with its tile, by the first rule that applies:
  - **Cables** (`[orient] cables`): the ends in `icon_state` (`"1-2"`) turn, lower end first. A
    type below the colour family that sets its own state (`green/straight/north_south`) becomes the
    family's type with the new ends, as autowire finds them; otherwise `icon_state` is set. `d1`
    and `d2`, if set, turn as they are.
  - **Types named by a dir** (`apc/north`), if all four siblings exist (cardinals, or diagonals):
    the sibling named by the new dir, which carries the right `dir` and offsets (an APC's 12/22, not
    a turned 22). Vars that only repeated the old type's go; others turn. If the types' own dirs
    aren't those of their names (some only use the name in `Initialize()`), `dir` turns as below.
    With a sibling missing (`/turf/space/transit`), the generic rule applies and it is noted.
  - **Anything else**: `dir` turns if the icon state shows several dirs or the map sets it (a
    vending machine's doesn't). A dir the sprite doesn't show stays set even at its type's value, so
    later turns still turn it; saving's sanitize drops it if it ends there. Pixel offsets turn as a
    vector, except for `[[pixel_offsets]]` types (lights): an offset that is the table's for the old
    dir becomes the one for the new dir, and others stay (the game replaces them). Offsets a type
    sets to a non-constant (`rand()`) and a `dir` set to null are left alone.
  - Mirroring also swaps `mirror_pairs` (`tvalve` and `tvalve/mirrored`, subtypes too), and uses
    `mirror_dirs` tables for types whose dir names something other than a direction: floor decals
    cut by blend.dmi's `corner`, `diagonal` and `threethirds` states name quarters of the tile, as
    autodecals lays them. Other mirrors and turns follow from the one mirror table.
  - Areas never change. Atoms covering more than their tile (`bound_width`/`bound_height` over a
    tile, or a `[orient] tile_count_vars` var over 1, as a multi-tile door's `width`) turn but stay
    at their tile, so they are noted. Notes are counted per message in a `Report`.
  - Results are cached per orientation and prefab: maps repeat prefabs a lot.
- Considered and dropped: working out mirrored dirs from the sprites (which dir's frame is the
  mirror image of another's). Symmetric sprites match their own dir (a mirrored pump would keep its
  flow), and the decal sprites don't match at all.
- `orient_map` turns a whole map as one `SetGrid` (every atom, hidden ones too; keys stay with
  their places). `turn_tiles` places tiles turned within their bounding box about a `Pivot`.
- `ToolState::orient_selection` turns what is visible on the selected tiles, as moving the
  selection does: tiles left get what the selection covered (or the default turf and area), and it
  floats on, remembering what it lands on. The pivot is the bounding box's centre (in half tiles),
  rounded down, and is kept while it floats, so turning back and forth puts it back exactly. A turn
  that would leave the map is refused. One undo step each. With no selection, `ToolState::orient`
  turns the atoms of the hovered tile in place.
- App: R and Shift+R turn clockwise and anticlockwise, H and V flip horizontally and vertically
  (the selection, or the hovered tile). The same are in the Edit menu and the tile menu's "Rotate or
  Flip"; Map > "Rotate or Flip Map" turns the whole map (and a half turn). What a turn noted shows
  in the status bar ("N to check"), each message with its tiles, which Show cycles through.
- Tested: the rules on a tiny codebase, selections and whole maps turning and undoing, and (Aurora)
  every map turned four times and mirrored twice comes back as the game reads it, making no types
  the code lacks (about 90 s for all 351 maps, six turns each).

## Testing

- Every `Op` and tool has unit tests in its crate, including that applying the inverse restores the
  original state. Property tests (`proptest`, `sleepydmm-map/tests/ops.rs`) apply random
  transactions to a fixture map and check that undo restores it, redo reapplies it, and the edited
  map saves and loads back the same.
- Small fixture maps live in the repo, under each crate's `tests/fixtures/`.
- **Corpus test** (`crates/sleepydmm-map/tests/corpus.rs`): for every `.dmm` under an Aurora
  checkout, (a) load, save and reload; it must be functionally identical (tile by tile), and text
  changes are reported; (b) the same with value spellings removed, so every value goes through
  `format_value`; (c) put a new obj on one tile, save, and check the text diff is at most the old
  grid line out and one dictionary entry plus one grid line in. It runs only when the
  `SLEEPYDMM_AURORA_DIR` environment variable is set, so it is skipped elsewhere. It takes about a
  minute.
- Environment tests (`sleepydmm-env/tests/environment.rs`) write a tiny codebase to a temp folder:
  DM code covering inheritance, `parent_type`, defines and non-constant vars, and `.dmi` files
  generated with `lodepng` whose frames each have their own colour, so tests can check which frame
  was picked and that the atlas holds its pixels.
- `sleepydmm-env/tests/aurora.rs` loads the Aurora `.dme` and checks a map's sprites, opt-in with
  the same `SLEEPYDMM_AURORA_DIR`. For every map, run `sleepydmm env-check`.
- `sleepydmm-core/tests/aurora.rs` (same opt-in) checks that sanitizing changes no Aurora map, and
  that it does remove redundant vars put back on each type of a real map.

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

### Stage 1 — map core and CLI (done)
- [x] Ops, transactions, undo/redo, all tested (unit and property tests)
- [x] Key assignment matching StrongDMM (and mapmerge2). Result: 351/351 Aurora maps still
  byte-identical, and a one-tile edit gives the minimal diff on all 351.
- [x] Tile-based map diff
- [x] CLI: roundtrip, set-var, remove-var, replace, delete, diff. Edit commands take a file or a
  directory, write nothing if any map fails, and have `--dry-run`. Editing a map and reversing the
  edit saves it byte-identical.

### Stage 2 — environment (done)
- [x] Atom type tree and var resolution
- [x] `.dmi` loading, icon frame selection, texture atlas. Result: `env-check` draws 99.6% of the
  41,860 distinct prefabs on all Aurora maps (the rest is stale map data). The render spike
  (`sleepydmm-app --dme ... --map ...`) now draws real sprites: Horizon z=1 builds in 0.36 s
  (loading 226 icon files) and draws at 56 fps zoomed out, about 1,160 fps at 1:1.
- [x] `configs/aurora.toml` format and loading

### Stage 3 — viewer (done)
Core in `sleepydmm_core::view` and `inspect`, tested; checked by hand in the running app. Horizon
(4 z-levels) loads in 0.96 s and draws at 63 fps zoomed to fit, about 1,100 fps at 1:1.
- [x] Four-panel layout, open environment, open maps in tabs (background loading; maps need a
  loaded environment, as in StrongDMM; File > Open Available Map lists the `.dmm` files under the
  environment)
- [x] Map rendering, pan/zoom, z-levels, hovered tile coordinates (StrongDMM controls: middle
  mouse or Space+drag pans, √2 zoom steps, Ctrl+Up/Down; chunks built lazily within a frame budget,
  meshes drawn on a transformed egui layer without per-frame copies)
- [x] Multi-Z rendering (lower z-levels under a 35% shadow, Ctrl+0, on by default, as StrongDMM)
- [x] Visibility filters (View menu Ctrl+1..4, Show All; checkbox mode in the environment tree)
- [x] Read-only prefabs panel (variants of the selected type in open maps) and variables panel
  (name and value columns split half and half, divider draggable; globals left out; tmp, const and
  static vars hidden unless toggled, as StrongDMM)
- [x] Per-panel text size: Ctrl+wheel over the environment tree, prefabs or variables panel, 10%
  steps (defaults 150%, 200%, 100%); Window > Reset Layout restores sizes, text sizes and the
  variables divider

### Stage 4 — editing at StrongDMM parity (done)
Split in three; each ends with something usable. StrongDMM has 7 tools (Add, Fill, Select, Move,
Pick, Delete, Replace); we follow them, Alt and Ctrl behaviour included.
Space to pan the view was done in stage 3.

#### Stage 4a — place and save (done)
- [x] Tool framework in core (press, drag, release on tiles; Alt/Ctrl; one undo step per stroke;
  highlight of affected tiles)
- [x] Atom under the mouse: pixel hit test on the drawn sprites, topmost visible first
- [x] Add (Alt: an obj replaces every obj, a turf/area stacks), Fill (Ctrl: border only), Pick,
  Delete (Alt: drag to clear tiles of visible atoms), Replace
- [x] Deleting the last turf or area puts back `/world`'s default
- [x] Selected prefab from the prefabs panel is what tools place
- [x] Undo/redo, save, save as, save all; warn about unsaved maps on close
- [x] Toolbar, tool hotkeys (1 Add, 2 Fill, 3 Select, 4 Move as StrongDMM; 5–7 Pick, Delete, Replace)

#### Stage 4b — selection and tile menu (done)
Core in `sleepydmm_core::tools`, `selection` and `clipboard`, tested; see
[Operations and undo](#operations-and-undo) for the behaviour.
- [x] Select tool: a rectangle (stored as a set of tiles), drag inside it to move its contents
  (floating, as StrongDMM's)
- [x] Copy/cut/paste/delete (visible paths only; app clipboard shared by tabs; paste at hovered
  tile, bottom-left anchor, then selected); Ctrl+C/X/V, Delete, Ctrl+D, Edit menu
- [x] Move tool (drag one atom; Shift-drag nudges `pixel_x/y`)
- [x] Right-click tile menu: coordinates, undo/redo, clipboard; per atom: quick edit (nudge, dir),
  move to top/up/down/bottom (objs and mobs), select, delete, replace, reset to default. Search
  moves to 4c, which builds search.

#### Stage 4c — variables, prefabs, search, map settings (done)
Search is by exact type (subtypes are in the TODO list), and "limit to selection" uses the
Select tool's tiles rather than StrongDMM's bounds sliders. Sanitize is on by default: Aurora's
own tests require sanitized maps.
- [x] Variables panel editing: instance mode (Pick) vs prefab mode (prefabs panel; replaces every
  copy), value parsing, reset per var, setting the type default removes the var; Show modified
  only, Show types, Show pins, Show tmp/const/static
- [x] Prefabs panel menu: new, delete, generate icon states, generate directions, copy type, search
- [x] Search by type or prefab (no typed prefab IDs): jump, select, delete, replace, delete/replace
  all, limit to selection; "Search" in the tile menu
- [x] StrongDMM's "sanitize variables" (a toggle, on by default): its own undo step before
  writing, dropping vars equal to the type default
- [x] New map, resize map

### Stage 5 — polish
Split in three, like stage 4. StrongDMM is no longer the reference (except for hotkeys).

#### Stage 5a — small UI wins (done)
- [x] No more reading StrongDMM source (except for hotkeys); we are improving beyond StrongDMM now
- [x] Left panel right click on a type: find on map (search by type), copy type, go to definition
  (opens VS Code at the type's first definition, `code -g file:line`)
- [x] Hotkeys: holding Space pans as the middle mouse button does (no click needed); holding S
  switches to Pick until it is released (5 still switches for good)
- [x] Help > About: name, version, license

#### Stage 5b — map feedback (done)
- [x] Atom tinted green when mousing over it with the pick tool (the green square can stay too);
  also with Replace and Move, and red with Delete
- [x] Show atom ghost when in Add or Fill tool (on the hovered tile; while dragging Fill, on every
  tile of the rectangle)
- [x] Add tool with pixel offset: with Shift, an obj or mob is placed moved by how far the mouse
  is from the tile's centre (added to its own `pixel_x/y`), one per click; the ghost follows the
  mouse. Turfs and areas ignore Shift.

#### Stage 5c — saved data, filters, search (done)
- [x] Saved user data: recent environments and maps, pins, sanitize toggle, panel sizes, font sizes, etc
  (also: reopen the last session at startup, multi-z, variables panel options). Filters are not
  saved: the app always starts showing everything but areas
- [x] Preset filters in the left panel from `configs/aurora.toml` (pipes, wires, map_effects,
  floor_decals): click hides/shows like Ctrl+1..4; right click: "show only this" and "show only
  this among objects" (turfs and areas stay as they are). In their own resizable panel below the
  tree, as plain clickable text; areas hidden by default; Show All (but areas) and Show All (incl.
  Areas)
- [x] Search can group found atoms by area (toggle), groups sorted by number of results
- [ ] Maybe: Perf work in loading the .dme (moved to its own session; reopening the last
  environment at startup already hides most of the wait)

### Stage 6 — selection and focus (done)
Shape selections beyond rectangles, then narrow the view to what matters: the selection, or what
a search found. Selecting single atoms (rather than tiles) is left for later; so is
"select-in-selection" until its use is clearer.

#### Stage 6a — shaping the selection (done)
- [x] Adjusting selection with the Select tool: Shift-drag adds a rectangle, Ctrl-drag removes one
  (also when starting inside the selection: with Shift or Ctrl held, a drag adjusts rather than
  moves). Adjusting ends a floating selection
- [x] Select Room (tile menu): flood fill (4-way, one z-level) from the tile, stopped by tiles
  holding a room boundary. Boundaries come from `[select_room]` in the codebase config: `stop`
  types (with subtypes) minus `except` types (with subtypes). Aurora: doors, walls, mineral,
  window spawners; firedoors excepted
- [x] Select Area (tile menu): flood fill through tiles with the same area (same area prefab)
- [x] Both have "Without Walls" (the default) and "With Walls" (the fill plus one ring of tiles
  around it, diagonals included, whatever is on them)

#### Stage 6b — focus (done)
- [x] Focus on Selection: everything outside the selected tiles is dimmed (other z-levels
  entirely). The focus keeps the tiles it was made from, so the selection can then change inside
  it; Clear Focus ends it. View only: editing outside the focus still works (may be revised with
  atom selection)
- [x] Filter searched atoms (search panel): show only what was found (other objs and mobs hidden;
  turfs and areas as the type filters say), or hide what was found. Follows the results as they
  are found again
- [x] Search "In focus": results only on the tiles in focus, like "In selection"

### Stage 7 — search and replace (done)
Split in three. Searching by prefab already works (from the menus). A search combines a type with
at most one var: the use is finding one value (say, a `req_access`) across many kinds of atom, not
matching several vars at once.

#### Stage 7a — type and var search (done)
- [x] Type match: exact, with subtypes, or subtypes only; no type means all types. "Find with
  Subtypes" in the environment tree
- [x] Var condition: a var name and, optionally, a value (is / is not), matched against vars set on
  the map only, or against the value set or inherited. No "any var changed", no text matching
- [x] "Search for This Var" on a row of the variables panel

#### Stage 7b — narrowing and bulk var edits (done)
- [x] Group results by type, with counts; with "By area", by type within each area
- [x] A checkbox per group (areas too) to leave it, and only it, out of the results (and so of
  Delete All and Replace All)
- [x] Set Var on All and Reset Var on All, on the results

#### Stage 7c — Replace Base Type (done)
Swap the base of a set of types, keeping their subpaths: `…/corner/dark_green`, `/diagonal` and
`/full` become `…/corner/dark_blue`, `/diagonal` and `/full`. Nothing about it is specific to
floor decals.
- [x] Dialog: scope (the selection, if any, or the whole map), the types found under the base with
  counts, and candidates: only types that have all the same subpaths (no partial ones), siblings
  first, with icons and a filter box; a preview of each old and new type
- [x] Keeps instance vars; one undo step; logic in core, tested
- [x] Opened from the environment tree; also try the prefabs menu and the tile menu's atoms (there
  the base starts at the atom's type and can be moved up)

### Stage 8 — working across maps
Look at one map while working on another (a medical bay while building a first aid corner
elsewhere), or at two corners of the same map, and have a place for scraps. Panes are as in
VS Code: each has its own tabs. No freely dockable windows, and the side panels stay put.

#### Stage 8a — split view
- [x] Split Editor Right (in the ⏷ menu after a pane's tabs, which also opens maps in it): two
  panes side by side, each with its own tabs, camera, z-level, selection and status bar
- [x] Any map in either pane, the same one in both too: one document and one undo history, shown
  by two views
- [x] The focused pane (the one last clicked) is what the tools, panels, menus and shortcuts act
  on; copy and paste work across panes
- [x] The pane menu lists the maps open in the other pane, to show them in this one too
- [x] Open Available Map has a collapsible section of recent maps above the list of all of them

#### Stage 8b — scratchpad
- [x] One scratchpad map per codebase, for common prefabs and trial edits: an ordinary `.dmm` in
  the app's data folder, kept between sessions (it saves itself)
- [x] It copes with types the loaded codebase lacks or has changed (mappers switch branches):
  such atoms are kept with their vars and drawn as placeholders, as on any map. A scratchpad file
  that can't be read at all is reported and never overwritten
- [x] Split Editor Right opens it in the new pane (since 8d: leaving the single layout does), and
  the pane menu (and File menu) has Open Scratchpad

#### Stage 8c — edit in a temporary map
Postponed (8d was done first): it isn't expected to be a common need.
- [ ] Take the selected tiles (rectangle, room or area) into a temporary map, whole: hidden atoms
  and areas too
- [ ] The originals stay on the main map, marked; "bring back" replaces them as one undo step, only
  the extracted tiles (so any shape is safe), and warns first if they changed in the meantime.
  Cancelling costs nothing

#### Stage 8d — layouts
Picking a layout replaces Split Editor Right. Panes can't be split any further, and there are
still no freely dockable views.
- [x] Six layouts, chosen in the View and pane menus: single, side by side, stacked, one left and
  two right, two left and one right, 2×2 grid
- [x] Borders between panes can be dragged
- [x] Changing layout keeps every map open, moving tabs to the nearest pane
- [x] Middle click closes a view (any but the main one), stepping down to a smaller layout

### Stage 9 — editing atoms
Finer control over single atoms and their vars.

#### Stage 9a — variables panel (done)
Which lines are listed is worked out in core (`inspect::var_lines`), and tested.
- [x] With "Modified only", the pinned section still shows every pinned var, modified or not
  (later "Modified first" and "Pins first", Stage 15)
- [x] Pinned vars the atom lacks are listed last in the pinned section, greyed out and read-only
- [x] The pinned section is on top also when grouping by type

#### Stage 9b — var inputs (done)
Core in `var_input`, tested; see [Operations and undo](#operations-and-undo).
The text box stays for every var, and a value changes only when it is edited, so spellings in the
map aren't rewritten.
- [x] `dir`: a dropdown with arrows and names (`↓ S (2)`) of the dirs the icon state has, and
  previous/next buttons
- [x] `color` (that var only): a swatch that opens a colour picker, for a hex value or none; other
  values (named colours, matrices) are text only
- [x] `pixel_x`, `pixel_y`: drag to change, one undo step per drag

#### Stage 9c — atom order in a tile (done)
The order of a tile's atoms in the file is their draw order within a plane and layer, and their
spawn order in game. Only that order is edited, never `layer`. Move Up/Down exist in each atom's
submenu; this makes them quick.
- [x] ▲▼ buttons on each obj and mob row of the tile menu, left of the submenu arrow; the menu stays
  open. Turfs and areas have none, and nothing moves below them
- [x] The menu lists objs and mobs topmost first (the reverse of file order), then the turf and
  area, so ▲ moves a row up and draws it over the one it passes
- [x] The rows are egui `SubMenu`s on a button of our own, which says where the ▲▼ go; no tile
  panel was needed

#### Stage 9d — place with direction (done)
A drag keeps the dir aimed at where the button went down: it enters further tiles at their edges.
The toggle is in the toolbar only while Add is the tool.
- [x] In Add (not Fill), the mouse's position in the tile picks the `dir`: with a 4-dir icon state
  the nearest edge (four triangles), with an 8-dir one a 3×3 grid whose centre keeps the prefab's
  dir. States with one dir are placed as usual. The ghost shows the result
- [x] On while a toolbar toggle (Aim Dir, saved between runs) is set or Ctrl is held; combines
  with Shift (pixel offset) and Alt
- [x] Only `dir` is set (a type's default removes the var); no pixel offsets for wall-mounted things

### Stage 10 — pane menu and empty screens (done)
- [x] Map size (X, Y, Z, Apply) in the ⏷ menu after a pane's tabs, for the map shown there
- [x] Screenshots from the same menu: to a PNG file or the clipboard, of the z-level or only the
  selected tiles, as the filters show it, on black
- [x] Without an environment the window offers recent environments, and recent maps of any of them
  (picking one loads its environment too)
- [x] A pane without a map lists the maps open in other panes and recent maps
- [x] Follow-ups: half resolution screenshots, resized maps copy the bottom right corner's turf
  and area, recent lists left-aligned

### Stage 11 — basic auto-tools
Autopipe and autowire: see [Autopipe and autowire](#autopipe-and-autowire). Markers stay the 4-way manifold; if Aurora
gets a dedicated autopipe helper type, support it too.

#### Stage 11a — port (done)
- [x] Autopipe and autowire in core, with Aurora's rules in `configs/aurora.toml`
- [x] Improvements over the originals: connections as in game (universal adapters, pumps, valves,
  every vent...), all pipe families and both variants, markers on the map edge, type defaults
- [x] Tools menu: on the selection or the whole map; the selection in the tile menu too
- [x] A window per tool: scope, which pipes or cable colours, and the results
- [x] Pipes a marker's result makes redundant are removed
- [x] Focus on Selection greyed out for a single tile
- [x] CLI `autopipe` and `autowire`

#### Stage 11b — better autopipe (done)
See [Autopipe and autowire](#autopipe-and-autowire). Turning vents and scrubbers to face a pipe
was dropped: routing doesn't touch devices.
- [x] Routing: connect the vents, scrubbers and open pipe ends of a selection, avoiding walls
- [x] Preview: targets outlined and new pipes shown before Run
- [ ] Maybe: reshape existing pipes in a selection without placing markers

#### Stage 11c — better autowire (done)
See [Autopipe and autowire](#autopipe-and-autowire). Only APCs: they are the common case, so
terminals and SMESes were dropped.
- [x] Routing: connect the APCs and loose cable ends of a selection, as in 11b
- [x] Knots under APCs, from markers and from routing
- [x] Preview, as in 11b
- [ ] Maybe: reshape existing cables without placing markers

#### Stage 11d — autodecals
Floor decals on the selected tiles (any shape), for now only colours of
`/obj/effect/floor_decal/corner`. No special handling of odd selections: the preview shows what
they get.
- [x] Patterns: borders, checkerboard, inverse checkerboard, and each of them in two colours
- [x] A window (Tools menu, and the selection's tile menu): colours, replacing existing corner
  decals, one undo step
- [x] Preview before Run
- [x] Door markings option

### Stage 12 — small things (done)
- [x] App icon: a square `assets/icon.png`, if there is one, becomes the window's, the loading
  screen's and the `.exe`'s (`build.rs`). Drawn by `assets/make_icon.py`: three gold Zs on purple
- [x] Loading screen: the icon and a quote from `assets/quotes.txt`, for at least two seconds. It
  takes the whole window, as the maps still open are about to close
- [x] "Update available" in the menu bar: GitHub's latest release, asked at most once a day (one
  anonymous request to the public API); Help > Check for Updates Daily turns it off
- [x] Map > Show in Explorer and Go to File (VS Code)
- [x] Open Available Map: a double click opens; clicks select (Shift a range, Ctrl one more or
  less) and Open opens them all
- [x] Holding D deletes, as S picks; Ctrl+Shift+T (File > Reopen Closed Map) reopens the last tab
  closed
- [x] Map comments: the `name` and `desc` of the types in the config's `[doc_comments]` are written
  on the map, `\n` breaking lines, the desc `text_pixel_size` map pixels high. In screenshots since stage 15
- [x] Abstract types (config `abstract_var`, Aurora's `ABSTRACT_TYPE()`) are greyed out in the
  tree and can't be placed: not by the tools, Replace, or as a new base. Their menu works, and
  atoms of them already on a map can still be moved, copied and pasted

### Stage 13 — screenshotting (done)
- [x] All z-levels up to the current one side by side, each alone
- [x] The same stacked: 1, 2 above 1, 3 above 2 above 1, ...
- [x] `/turf/template_noop` isn't drawn, so it is black as the background

### Stage 14 — smoothing
See [Smoothing](#smoothing).

#### Stage 14a — walls (done)
- [x] View > Smooth Walls: walls joined to their neighbours, with their material's icon, colour
  and reinforcement

#### Stage 14b — windows (done)
- [x] Window frames, full windows and grilles smoothed, blending into walls
- [x] Window spawners drawn as the frame, grille and window they spawn; walls join them
- [x] The menu item is View > Smooth Walls and Windows

#### Stage 14c — tables and painted doors (done)
- [x] Tables joined to the tables around them, from their material, reinforcement and carpet;
  windows keep them apart
- [x] Airlocks drawn in their paint colours, with `door_paint` markers on their tile applied
- [x] Lights at the pixel offsets `set_pixel_offsets()` gives them by dir (`[[pixel_offsets]]`)
- [x] The menu item is View > Draw as in Game

### Stage 15 — small things (done)
- [x] Focus blocks editing, always: while a focus is on, the tools, paste, delete and Move change
  only tiles in focus; whatever would land outside it is dropped (6b left it view-only)
- [x] Tile inspector: a tab beside Prefabs and Search, a better tile menu for one tile, chosen
  with Inspect in the tile menu and kept until another is inspected. Every atom of the tile
  (hidden ones greyed out), ordered as in the tile menu (objs and mobs topmost first, then turf
  and area), with its icon, type and the vars set on it, editable as in the variables panel; ▲▼
  to reorder objs and mobs (as 9c). Clicking an atom selects it for the variables panel, where
  other vars can be set, and the dir, colour and pixel inputs are (`tile_inspector.rs`,
  `inspect::instance_vars`)
- [x] Scroll wheel over the z-level ⏶⏷ arrows changes the z-level
- [x] F with the mouse over the types tree toggles its visibility mode (the 👁 button): F, hide a
  type or two, F again
- [x] Autocircle tool (in the toolbar): width, height and band width (0: filled) in boxes beside
  the tools; a click places the selected type (or prefab) as an ellipse centred on the hovered
  tile (on the corner between tiles for even sizes). A ghost shows it first; turfs and areas are
  replaced as Add does, objs and mobs added; one undo step. Hotkey 9 (`shapes::Ellipse`). A band
  is the tiles within that many of the outside, diagonals included, so a ring of walls joins up
- [x] Flood fill tool: from the clicked tile, every connected tile (4-way, one z-level) with the
  same turf prefab (the same area prefab while areas are shown), stopping at the edge of the
  selection or focus if there is one. Each gets the selected type: a turf or area replaces, an obj
  or mob is added. A ghost shows the fill first; one undo step. Hotkey 8; switching between
  Select and Flood Fill keeps the selection (`selection::flood_region`)
- [x] Access lists in the variables panel (and the tile inspector): the ids of `req_access` and
  `req_one_access` shown one per line (also a single id) as the access datums they are
  (`…/horizon/paramedic (67)`, the datum's `desc` on hover), each with Go to Definition and an ✕
  to remove it; unknown ids flagged. A searchable picker adds one. Values stay plain numbers, and
  the text box stays. Ids are read from the environment at `.dme` load (every non-abstract
  subtype of `/datum/access` and its `id`; Aurora tests that they are unique); the var names,
  the base type and its id var are in the codebase config. The tile inspector shows the list
  under the var; the variables panel shows it above the vars when the var's 🔑 is clicked, and on
  hover of the value (`access_view.rs`, `core::access`)
- [x] Map comments in screenshots, as the view writes them (`comment_text`; see
  [Rendering](#rendering))
- [x] Text vars (`name`, `desc`; `TEXT_VARS`) typed as text, without quotes, in the variables
  panel and the tile inspector: a `"` gets its backslash, other escapes (`\improper`) stay as
  typed, and empty text is `""`, never null (`text_of`, `text_value`). A `""` toggle beside the
  box types it as written instead; a value that isn't text (null, a number, from another editor)
  is shown as written with a ⚠
- [x] Variables panel: "Modified only" became "Modified first" (pinned vars, then a Modified
  section of the vars set, then a bigger gap and Unmodified), and "Pins first" (on by default)
  turns off listing pinned vars in a section on top, apart from the Pins toggle that shows the
  pin buttons
- [x] Variables panel: "Hide unmodified" leaves out the vars not set on the instance or prefab
  (pinned vars stay)
- [x] Typing in a text box ends (taking what was typed) when the mouse comes onto the map or
  presses any button on it, so middle-drag, Space and the tool hotkeys go to the map
- [x] Dir control in the status bar, left of the z-level arrows: the dir of the atom picked on
  the map (Pick or Move; instance mode), else of the prefab to place, while its icon state has
  several dirs. A button per cardinal (the current one highlighted), and the wheel over them
  turning it clockwise or back through the state's dirs (`prefab_dir`, `turned` in
  `core::var_input`). A picked atom is turned in place, an undo step each; a prefab to place is
  selected turned (listed with the map's), leaving the map's copies alone, unlike a `dir` edit of
  a prefab in the variables panel (Replace Prefab)
- [x] Map comments' sprites aren't drawn on the levels below the one on show (multi-Z view,
  multi-Z and Stacked screenshots), as their text is written only on their own level
  (`doc_comments::without_comments`)
- [x] Unknown types: a map with types the codebase doesn't have opens a window on load (also Map >
  Unknown Types...) listing each with its count, to Remove (a turf or area gets the default one)
  or Replace with a typed type of the same kind, keeping vars ("Selected" fills in the types
  panel's type); each is an undo step, and the window closes when none are left
  (`core::unknown_types`, `unknown_types.rs`)
- [x] Prefabs list: each prefab on two lines, its type (and count) then its vars, smaller and
  greyed out, as StrongDMM

### Stage 16 — mapmanip (done)
See [Mapmanip](#mapmanip). Example: `maps/away/scenarios/modular_freelancer_ship` (seven
manipulations; storage insert points only appear once the main submaps are in).

#### Stage 16a — core and CLI (done)
- [x] Aurora's mapmanip copied into `sleepydmm-mapmanip`, with marked hooks (see `UPSTREAM.md`)
- [x] Read a `.jsonc` config (as the game does) and run it on a map with a seed, pinned variants
  and open maps in place of files: `core::mapmanip`, tested (noop turf and area, every `dir`,
  weight 0, singletons, no repeats, nested inserts, repeats, keys kept, errors)
- [x] Each run also reports what it did: per insert point, the region, the extract marker and its
  region in the submaps file, and which of the variants it was
- [x] Checks, without running (see [Mapmanip](#mapmanip))
- [x] CLI `mapmanip <file.dmm or dir> [--seed N] [--check] [--dme D]`: writes `x.mapmanipout.dmm`
  next to the map, as `tools/bapi/mapmanip.ps1` does (the game skips those files)
- [x] Aurora test: every Aurora config passes the checks and runs with four seeds

#### Stage 16b — preview (done)
- [x] Tools > Mapmanip, for the focused map: its manipulations, the check results, the seed,
  Preview and Regenerate. The config is read again when its file changes
- [x] The preview is drawn over the map in every view of it, each inserted submap outlined in
  yellow and labelled with its marker's last path part and which variant it is (`mid 2/3`). The
  outlines can be turned off. The status bar says a preview is shown, with Stop
- [x] While shown, the map can't be edited: edits, undo and redo are refused with a message (and
  the tile menu only offers Edit Source and Stop). Closing the window stops it
- [x] Regenerate rolls a new seed; a seed can be typed in to get a result back
- [x] Per insert point, the window lists the variants to pin (Random by default). Pins survive
  Regenerate, and are kept free for their own points; Clear Pins
- [x] Show (in the window) frames an inserted submap; Edit Source (window, tile menu) opens the
  submaps file and selects the submap there
- [x] Runs happen on a worker thread, again when an open submaps file changes (unsaved edits
  included, once a stroke ends), so an edit shows up in the preview

### Stage 17 — lighting
See [Lighting](#lighting).

#### Stage 17a — core (done)
- [x] `[lighting]` in the codebase config: the light vars, fixtures (vars, working bulb, area
  palette, night mode), area vars, starlight, the lighting plane
- [x] `view::Lighting`: lights of each tile, shadowcast, corner falloff, scaling and rounding as in
  game, area base light; each z-level when first asked for, then edit by edit, with chunk light
  versions. Tested: falloff values, colour, walls and opaque objs, areas, fixtures (offset,
  broken, night, random colour stable), starlight, edits and undo equal to a fresh build
- [x] Aurora test: every Horizon deck in under 2 s (about 60 ms), most floor lit, space lit

#### Stage 17b — app (done)
- [x] View > Lighting, saved; greyed out without lighting rules
- [x] Quads drawn multiplied by the light at their corners, planes over the darkness unlit;
  meshes rebuilt when a chunk's light changes; lower z-levels lit too with Multi-Z
- [x] The light of the tile under the mouse in the status bar

### Stage 18 — rotating and mirroring (done)
See [Orientation](#orientation).

#### Stage 18a — core and CLI (done)
- [x] `orient`: orientations, turning atoms by the rules above, `[orient]` in the codebase config
  (Aurora's cables, tvalves, floor decal tables, door widths), a report of what to check
- [x] Turning the floating selection (`ToolState::orient_selection`) and whole maps (`orient_map`)
- [x] CLI `orient <file.dmm or dir> cw|ccw|180|flip-h|flip-v --dme D [--dry-run]`
- [x] Aurora test: every map turned and mirrored back

#### Stage 18b — app (done)
- [x] Rotate clockwise and anticlockwise, flip horizontally and vertically: the selection (Edit
  menu, the selection's tile menu, hotkeys R, Shift+R, H, V), and the whole map (Map menu)
- [x] What to check after a turn, shown and listed (the status bar's "N to check" menu, with jumps)

### Stage 19 — small things
- [x] Paste tiles from the system clipboard, to share them over chat (Ctrl+V, Edit menu, tile
  menu); without tiles there, the ones copied last

### Stage X — Unorganized TODO
- [ ] Select all tiles in area (or area with all of its subtypes)
- [ ] in-game like rendering of tables
- [ ] Lighting in screenshots and the mapmanip preview
- [ ] Select-in-selection (vague: e.g. select a rectangle, right-click an atom, and select only the
  tiles in the selection holding that atom)
- [ ] Selecting single atoms (add/remove atoms to a selection, not only tiles)
- [ ] mapmerge2 tool integration (it solves map merge conflicts)
- [ ] Map diff against a PR or branch
- [ ] Map-aware merge conflict resolution on a local branch
- [ ] Room generation
- [ ] Airlock generation
- [ ] Maybe: mark and recall (mark spots with number keys, and pan the view back to them)

## Open questions

- Contents of the codebase config beyond the obvious (walls, pipes, cables, decals). Grows with
  new features.
