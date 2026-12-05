# SleepyDMM

A map editor for Space Station 13 `.dmm` maps, written in Rust. It works like
[StrongDMM](https://github.com/SpaiR/StrongDMM): open a codebase (`.dme`), browse its atoms, and edit
its maps in tabs. Built mainly for [Aurora](https://github.com/Aurorastation/Aurora.3) mappers.

> **Status:** in development. Usable for everyday mapping; expect rough edges, and keep your maps
> in git.

## Download

Get `SleepyDMM.exe` from the [latest release](../../releases/latest). It is a single portable file:
no installer, nothing else to download. Run it, then open your codebase's `.dme` and a map.

Windows may warn that the file is from an unknown publisher (it is not code-signed). Click
**More info**, then **Run anyway**.

`sleepydmm-cli.exe` is the optional command-line tool for scripted map edits; run it with `--help`.

## Features

- Everything StrongDMM does: atom tree, prefabs, search, variable editing, add/fill/select/pick/delete
  tools, undo/redo, copy/paste, hiding atom types (e.g. all areas), multiple z-levels.
- Small diffs: opening and saving a map doesn't rearrange it.
- A command-line tool for scripted map edits, using the same code as the editor.
- Auto-tools: autopipe, autowire, and floor decal patterns on a selection.
- Map comments written on the map, and abstract types that can't be placed.
- Says when a newer release is out (asks GitHub once a day; can be turned off).
- Planned: preview of Aurora's mapmanip submaps, map diffs against a PR,
  map-aware merge conflict resolution, room generation.

See [DESIGN.md](DESIGN.md) for the architecture and roadmap.

## Platform

Windows. There are no plans for a web build.

## Building

Requires Rust 1.95 or newer ([rustup](https://rustup.rs)) with the MSVC toolchain, which needs the
Visual Studio Build Tools ("Desktop development with C++"); rustup offers to install them.

```
cargo build --release      # target/release/sleepydmm-app.exe and sleepydmm.exe
cargo test
```

Releases are built by GitHub Actions when a `v*` tag is pushed (`.github/workflows/release.yml`).

## Credits

- [SpacemanDMM](https://github.com/SpaceManiac/SpacemanDMM) parses DM code, icons and maps.
- [StrongDMM](https://github.com/SpaiR/StrongDMM) is the editor this one is modelled on.

## License

GPL-3.0.
