# SleepyDMM

A map editor for Space Station 13 `.dmm` maps, written in Rust. It works like
[StrongDMM](https://github.com/SpaiR/StrongDMM): open a codebase (`.dme`), browse its atoms, and edit
its maps in tabs. Built mainly for [Aurora](https://github.com/Aurorastation/Aurora.3) mappers.

> **Status:** early development. Nothing usable yet.

## Planned features

- Everything StrongDMM does: atom tree, prefabs, search, variable editing, add/fill/select/pick/delete
  tools, undo/redo, copy/paste, hiding atom types (e.g. all areas), multiple z-levels.
- Small diffs: opening and saving a map doesn't rearrange it.
- A command-line tool for scripted map edits, using the same code as the editor.
- Later: room selection by walls, automatic floor decals, autopipe/autowire, preview of Aurora's
  mapmanip submaps, map diffs against a PR, map-aware merge conflict resolution, room generation.

See [DESIGN.md](DESIGN.md) for the architecture and roadmap.

## Platform

Windows. There are no plans for a web build.

## Building

Requires a stable Rust toolchain.

```
cargo build --release
cargo test
```

## Credits

- [SpacemanDMM](https://github.com/SpaceManiac/SpacemanDMM) parses DM code, icons and maps.
- [StrongDMM](https://github.com/SpaiR/StrongDMM) is the editor this one is modelled on.

## License

GPL-3.0.
