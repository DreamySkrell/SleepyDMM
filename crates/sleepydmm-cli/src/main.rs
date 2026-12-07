use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use eyre::{WrapErr, bail};
use sleepydmm_core::autoconnect::{self, PipeSkip, Scope};
use sleepydmm_core::bulk;
use sleepydmm_core::mapmanip;
use sleepydmm_core::orient::{Orientation, Reorienter, orient_map};
use sleepydmm_core::view::{AtomFilter, Visibility};
use sleepydmm_env::{CodebaseConfig, Environment, IconCache};
use sleepydmm_map::roundtrip::{RoundtripReport, roundtrip_file};
use sleepydmm_map::{Constant, GridMap, Prefab, Transaction, TypeFilter, diff_maps, parse_value};

#[derive(Parser)]
#[command(name = "sleepydmm", version, about = "SleepyDMM command-line tool")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Load and save maps, and report how the saved file differs from the original.
    ///
    /// Exits with an error if any map changes functionally (a tile's contents differ).
    Roundtrip {
        /// A .dmm file, or a directory to search for .dmm files (*.mapmanipout.dmm is skipped).
        path: PathBuf,
        /// Overwrite each map with the saved result.
        #[arg(long)]
        write: bool,
        /// Show the first changed lines of each map that is not identical.
        #[arg(short, long)]
        verbose: bool,
    },
    /// Load a codebase (.dme) and print how long it took and what it contains.
    EnvInfo {
        /// The .dme file.
        dme: PathBuf,
        /// Also print every var of this type (e.g. /obj/machinery/door), with its value.
        #[arg(long = "type", short = 't')]
        type_path: Option<String>,
    },
    /// Check that every atom in some maps can be drawn: report unknown types, missing icons or
    /// icon states, and render vars the parser can't evaluate.
    EnvCheck {
        /// The .dme file.
        dme: PathBuf,
        /// A .dmm file, or a directory to search for .dmm files (*.mapmanipout.dmm is skipped).
        maps: PathBuf,
        /// List at most this many entries per problem.
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Set a var on every instance of a type.
    SetVar {
        #[command(flatten)]
        target: Target,
        /// Var name.
        #[arg(long = "var")]
        name: String,
        /// The value, written as in a map file: 5, null, list(1, 2), "text" (with its quotes;
        /// Windows PowerShell drops them unless written as '\"text\"', so prefer --string).
        #[arg(long, allow_hyphen_values = true, required_unless_present = "string")]
        value: Option<String>,
        /// A string value, taken literally (no quotes needed). Note that Windows PowerShell 5.1
        /// also drops double quotes inside the text; write them as \" there.
        #[arg(long, allow_hyphen_values = true, conflicts_with = "value")]
        string: Option<String>,
    },
    /// Remove a var from every instance of a type, so it takes the type's default value.
    RemoveVar {
        #[command(flatten)]
        target: Target,
        /// Var name.
        #[arg(long = "var")]
        name: String,
    },
    /// Change every instance of a type to another type, in place.
    Replace {
        #[command(flatten)]
        target: Target,
        /// The new type path. Must be the same kind of atom (movable, turf or area).
        #[arg(long)]
        to: String,
        /// Drop the instances' vars instead of keeping them.
        #[arg(long)]
        drop_vars: bool,
    },
    /// Delete every instance of a type.
    Delete {
        #[command(flatten)]
        target: Target,
        /// The turf or area to put on tiles that lose their turf or area. Required when deleting
        /// turfs or areas.
        #[arg(long = "with")]
        replacement: Option<String>,
    },
    /// Give every 4-way manifold the pipe shape its neighbours call for.
    Autopipe(Connect),
    /// Replace every autowire cable marker with the cables its neighbours call for.
    Autowire(Connect),
    /// Run maps' mapmanip configs (x.jsonc beside x.dmm) as the game does when it loads them, and
    /// write each result to x.mapmanipout.dmm beside the map (the game skips those files). Maps
    /// without a config are skipped. Exits with 1 if a config has problems or fails to run.
    Mapmanip {
        /// A .dmm file, or a directory to search for .dmm files (*.mapmanipout.dmm is skipped).
        path: PathBuf,
        /// The seed for the random choices; the same seed gives the same result. Random if not
        /// given (the one used is printed).
        #[arg(long)]
        seed: Option<u64>,
        /// Only check the configs; write nothing.
        #[arg(long)]
        check: bool,
        /// The codebase's .dme file, to also check that the marker types exist.
        #[arg(long)]
        dme: Option<PathBuf>,
    },
    /// Rotate or flip whole maps. Atoms turn with their tiles: dirs, pixel offsets, types named by
    /// a dir (apc/north), cables and floor decals, by the codebase config's [orient]. Atoms that
    /// may need fixing by hand are listed.
    Orient {
        /// A .dmm file, or a directory to search for .dmm files (*.mapmanipout.dmm is skipped).
        path: PathBuf,
        /// How to turn the map.
        #[arg(value_enum)]
        how: Turn,
        /// The codebase's .dme file.
        #[arg(long)]
        dme: PathBuf,
        /// A codebase config to use instead of the built-in one for the .dme.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Print the tile-by-tile changes instead of writing the maps.
        #[arg(long)]
        dry_run: bool,
    },
    /// Compare two maps tile by tile (keys are ignored). Exits with 1 if they differ.
    Diff {
        before: PathBuf,
        after: PathBuf,
        /// Show at most this many changed tiles.
        #[arg(long, default_value_t = 200)]
        limit: usize,
    },
}

/// The maps autopipe and autowire work on.
#[derive(Args)]
struct Connect {
    /// A .dmm file, or a directory to search for .dmm files (*.mapmanipout.dmm is skipped).
    path: PathBuf,
    /// The codebase's .dme file.
    #[arg(long)]
    dme: PathBuf,
    /// A codebase config to use instead of the built-in one for the .dme.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Print the tile-by-tile changes instead of writing the maps.
    #[arg(long)]
    dry_run: bool,
}

/// How `orient` turns a map.
#[derive(Clone, Copy, ValueEnum)]
enum Turn {
    /// A quarter turn clockwise.
    Cw,
    /// A quarter turn anticlockwise.
    Ccw,
    /// A half turn.
    #[value(name = "180")]
    Half,
    /// Left and right swapped.
    FlipH,
    /// Top and bottom swapped.
    FlipV,
}

impl Turn {
    fn orientation(self) -> Orientation {
        match self {
            Turn::Cw => Orientation::CLOCKWISE,
            Turn::Ccw => Orientation::ANTICLOCKWISE,
            Turn::Half => Orientation::HALF_TURN,
            Turn::FlipH => Orientation::FLIP_HORIZONTAL,
            Turn::FlipV => Orientation::FLIP_VERTICAL,
        }
    }
}

#[derive(Clone, Copy)]
enum Tool {
    Autopipe,
    Autowire,
}

/// The maps and atoms an edit command works on.
#[derive(Args)]
struct Target {
    /// A .dmm file, or a directory to search for .dmm files (*.mapmanipout.dmm is skipped).
    path: PathBuf,
    /// The type path to match, e.g. /obj/item/device.
    #[arg(long = "type", short = 't')]
    type_path: String,
    /// Also match subtypes of the type.
    #[arg(long)]
    subtypes: bool,
    /// Print the tile-by-tile changes instead of writing the maps.
    #[arg(long)]
    dry_run: bool,
}

impl Target {
    fn filter(&self) -> eyre::Result<TypeFilter> {
        check_type_path(&self.type_path)?;
        Ok(TypeFilter {
            path: self.type_path.clone(),
            subtypes: self.subtypes,
        })
    }
}

fn main() -> eyre::Result<ExitCode> {
    match Cli::parse().command {
        Command::Roundtrip {
            path,
            write,
            verbose,
        } => roundtrip(&path, write, verbose),
        Command::EnvInfo { dme, type_path } => env_info(&dme, type_path.as_deref()),
        Command::EnvCheck { dme, maps, limit } => env_check(&dme, &maps, limit),
        Command::SetVar {
            target,
            name,
            value,
            string,
        } => {
            let filter = target.filter()?;
            let value = match (value, string) {
                (_, Some(text)) => string_value(&text),
                (Some(value), None) => parse_value(&value)?,
                (None, None) => unreachable!("clap requires one of them"),
            };
            edit_maps(&target.path, target.dry_run, |_, map| {
                Ok(bulk::set_var(map, &filter, &name, &value))
            })
        }
        Command::RemoveVar { target, name } => {
            let filter = target.filter()?;
            edit_maps(&target.path, target.dry_run, |_, map| {
                Ok(bulk::remove_var(map, &filter, &name))
            })
        }
        Command::Replace {
            target,
            to,
            drop_vars,
        } => {
            let filter = target.filter()?;
            check_type_path(&to)?;
            edit_maps(&target.path, target.dry_run, |_, map| {
                Ok(bulk::replace_type(map, &filter, &to, !drop_vars)?)
            })
        }
        Command::Delete {
            target,
            replacement,
        } => {
            let filter = target.filter()?;
            let replacement = match replacement {
                Some(path) => {
                    check_type_path(&path)?;
                    Some(Prefab::from_path(path))
                }
                None => None,
            };
            edit_maps(&target.path, target.dry_run, |_, map| {
                Ok(bulk::delete_type(map, &filter, replacement.as_ref())?)
            })
        }
        Command::Autopipe(args) => connect(&args, Tool::Autopipe),
        Command::Autowire(args) => connect(&args, Tool::Autowire),
        Command::Mapmanip {
            path,
            seed,
            check,
            dme,
        } => mapmanip(&path, seed, check, dme.as_deref()),
        Command::Orient {
            path,
            how,
            dme,
            config,
            dry_run,
        } => orient(&path, how, &dme, config.as_deref(), dry_run),
        Command::Diff {
            before,
            after,
            limit,
        } => diff(&before, &after, limit),
    }
}

/// A string var value with exactly this text. Map files store strings with their escapes, so `\`
/// and `"` are escaped.
fn string_value(text: &str) -> Constant {
    Constant::string(text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn check_type_path(path: &str) -> eyre::Result<()> {
    if !path.starts_with('/') || path.contains(char::is_whitespace) {
        bail!("`{path}` is not a type path (it should look like /obj/item)");
    }
    Ok(())
}

/// Applies an edit to every map of the target. Nothing is written if any map fails, so a
/// directory is never left half edited.
fn edit_maps(
    path: &Path,
    dry_run: bool,
    build: impl Fn(&Path, &GridMap) -> eyre::Result<Transaction>,
) -> eyre::Result<ExitCode> {
    let maps = find_maps(path)?;
    let mut to_write: Vec<(&Path, String)> = Vec::new();
    let mut errors = Vec::new();
    let mut tiles_changed = 0;

    for path in &maps {
        let result = (|| -> eyre::Result<Option<(usize, String)>> {
            let mut map = GridMap::from_file(path)?;
            let before = dry_run.then(|| map.clone());
            let applied = map.apply(build(path, &map)?)?;
            if applied.changes.is_empty() {
                return Ok(None);
            }
            if let Some(before) = before {
                print!("{}", diff_maps(&before, &map));
            }
            let tiles = if applied.changes.whole_map {
                map.grid().len()
            } else {
                applied.changes.tiles.len()
            };
            Ok(Some((tiles, map.to_tgm_string()?)))
        })();
        match result {
            Ok(Some((tiles, text))) => {
                println!("{tiles:>6} tiles  {}", path.display());
                tiles_changed += tiles;
                to_write.push((path, text));
            }
            Ok(None) => {}
            Err(e) => {
                println!("ERROR  {}: {e}", path.display());
                errors.push(path);
            }
        }
    }

    println!();
    println!(
        "{} maps: {} changed ({tiles_changed} tiles), {} failed",
        maps.len(),
        to_write.len(),
        errors.len()
    );
    if !errors.is_empty() {
        println!("Nothing was written.");
        return Ok(ExitCode::FAILURE);
    }
    if dry_run {
        println!("Dry run: nothing was written.");
    } else {
        for (path, text) in &to_write {
            std::fs::write(path, text).wrap_err_with(|| format!("writing {}", path.display()))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn connect(args: &Connect, tool: Tool) -> eyre::Result<ExitCode> {
    let config = match &args.config {
        Some(file) => CodebaseConfig::load(file)?,
        None => CodebaseConfig::for_dme(&args.dme).ok_or_else(|| {
            eyre::eyre!("no codebase config for this .dme; give one with --config")
        })?,
    };
    let missing = match tool {
        Tool::Autopipe => config.autopipe.is_none().then_some("autopipe"),
        Tool::Autowire => config.autowire.is_none().then_some("autowire"),
    };
    if let Some(section) = missing {
        bail!("the {} config has no [{section}] section", config.name);
    }
    let env = Environment::load(&args.dme)?;
    let (visibility, atom_filter) = (Visibility::new(), AtomFilter::Off);
    let scope = Scope {
        tiles: None,
        visibility: &visibility,
        atom_filter: &atom_filter,
    };
    edit_maps(&args.path, args.dry_run, |path, map| {
        let outcome = match tool {
            Tool::Autopipe => {
                let rules = config.autopipe.as_ref().expect("checked above");
                autoconnect::autopipe(map, &env, rules, &scope, &PipeSkip::default())
            }
            Tool::Autowire => {
                let rules = config.autowire.as_ref().expect("checked above");
                autoconnect::autowire(map, &env, rules, &scope, &BTreeSet::new())
            }
        };
        for left in &outcome.unresolved {
            println!(
                "left   {} {}: {} ({})",
                path.display(),
                left.coord,
                left.path,
                left.problem
            );
        }
        Ok(outcome.transaction)
    })
}

fn orient(
    path: &Path,
    how: Turn,
    dme: &Path,
    config: Option<&Path>,
    dry_run: bool,
) -> eyre::Result<ExitCode> {
    let config = match config {
        Some(file) => CodebaseConfig::load(file)?,
        None => CodebaseConfig::for_dme(dme).unwrap_or_else(|| {
            println!("No codebase config for this .dme: only dirs and pixel offsets turn.");
            CodebaseConfig::parse(
                "version = 1
name = \"\"
dme = \"\"",
                "default",
            )
            .expect("a minimal config")
        }),
    };
    let env = Environment::load(dme)?;
    let mut icons = IconCache::new(env.root_dir());
    let reorienter = RefCell::new(Reorienter::new(
        &env,
        &config.orient,
        &config.pixel_offsets,
        &mut icons,
    ));
    let orientation = how.orientation();
    edit_maps(path, dry_run, |path, map| {
        let mut reorienter = reorienter.borrow_mut();
        let tx = orient_map(map, orientation, &mut reorienter);
        for (note, count) in reorienter.take_report().check {
            println!("check  {}: {count} × {note}", path.display());
        }
        Ok(tx)
    })
}

fn diff(before: &Path, after: &Path, limit: usize) -> eyre::Result<ExitCode> {
    let old = GridMap::from_file(before)?;
    let new = GridMap::from_file(after)?;
    let diff = diff_maps(&old, &new);
    if diff.is_empty() {
        println!("no differences");
        return Ok(ExitCode::SUCCESS);
    }
    if diff.size_before != diff.size_after {
        println!("size {} -> {}", diff.size_before, diff.size_after);
    }
    for tile in diff.tiles.iter().take(limit) {
        print!("{tile}");
    }
    if diff.tiles.len() > limit {
        println!("... and {} more tiles", diff.tiles.len() - limit);
    }
    println!("{} tiles differ", diff.tiles.len());
    Ok(ExitCode::from(1))
}

fn roundtrip(path: &Path, write: bool, verbose: bool) -> eyre::Result<ExitCode> {
    let maps = find_maps(path)?;
    let mut identical = 0;
    let mut lossy = 0;
    let mut failed = 0;
    let mut lines_added = 0;
    let mut lines_removed = 0;

    for map in &maps {
        match roundtrip_file(map) {
            Ok((report, saved)) => {
                print_report(map, &report, verbose);
                identical += usize::from(report.is_identical());
                lossy += usize::from(!report.is_lossless());
                lines_added += report.lines_added;
                lines_removed += report.lines_removed;
                if write && report.is_lossless() && !report.is_identical() {
                    std::fs::write(map, saved)
                        .wrap_err_with(|| format!("writing {}", map.display()))?;
                }
            }
            Err(e) => {
                failed += 1;
                println!("ERROR      {}: {e}", map.display());
            }
        }
    }

    println!();
    println!(
        "{} maps: {identical} identical, {} with text changes (+{lines_added} -{lines_removed} lines), {lossy} LOSSY, {failed} failed",
        maps.len(),
        maps.len() - identical - failed,
    );
    if write {
        println!("Lossless maps with text changes were written back.");
    }
    Ok(if lossy + failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn print_report(map: &Path, report: &RoundtripReport, verbose: bool) {
    let status = if !report.is_lossless() {
        "LOSSY"
    } else if report.is_identical() {
        "identical"
    } else {
        "changed"
    };
    print!("{status:<10} {}", map.display());
    if !report.is_lossless() {
        print!(" ({} tiles differ)", report.changed_tiles);
    }
    if !report.is_identical() {
        print!(" +{} -{} lines", report.lines_added, report.lines_removed);
    }
    if report.key_length_before != report.key_length_after {
        print!(
            " key length {} -> {}",
            report.key_length_before, report.key_length_after
        );
    }
    println!();
    if verbose && !report.is_identical() {
        for line in &report.sample {
            println!("    {line}");
        }
    }
    if verbose && !report.is_lossless() {
        println!("  tiles that differ after re-loading:");
        for tile in &report.lossy_sample {
            println!("    {tile}");
        }
    }
}

fn mapmanip(
    path: &Path,
    seed: Option<u64>,
    check_only: bool,
    dme: Option<&Path>,
) -> eyre::Result<ExitCode> {
    let env = dme.map(Environment::load).transpose()?;
    let known = env
        .as_ref()
        .map(|env| move |path: &str| env.find(path).is_some());
    let known: Option<&dyn Fn(&str) -> bool> = known.as_ref().map(|f| f as &dyn Fn(&str) -> bool);
    let seed = seed.unwrap_or_else(random_seed);
    if !check_only {
        println!("seed {seed}");
    }
    let mut failed = false;
    let mut found = 0;
    for map_path in find_maps(path)? {
        let config_path = mapmanip::config_path(&map_path);
        if !config_path.exists() {
            continue;
        }
        found += 1;
        let config = match mapmanip::read_config(&config_path) {
            Ok(config) => config,
            Err(error) => {
                println!("error  {}: {error}", config_path.display());
                failed = true;
                continue;
            }
        };
        let map = GridMap::from_file(&map_path)?;
        let dir = map_path.parent().unwrap_or(Path::new("."));
        let problems = mapmanip::check(&map, dir, &config, &[], known);
        for problem in &problems {
            println!("error  {}: {}", config_path.display(), problem.message);
        }
        failed |= !problems.is_empty();
        if check_only || !problems.is_empty() {
            if problems.is_empty() {
                println!("ok     {}", config_path.display());
            }
            continue;
        }
        let options = mapmanip::Options {
            seed,
            ..mapmanip::Options::default()
        };
        match mapmanip::run(&map, dir, &config, &options) {
            Ok(outcome) => {
                let out = map_path.with_extension("mapmanipout.dmm");
                outcome.map.save(&out)?;
                println!(
                    "wrote  {} ({} submaps inserted)",
                    out.display(),
                    outcome.inserted.len()
                );
            }
            Err(error) => {
                println!("error  {}: {error}", map_path.display());
                failed = true;
            }
        }
    }
    if found == 0 {
        println!("no maps with a mapmanip config in {}", path.display());
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// A seed from the clock, for runs not given one.
fn random_seed() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(std::time::SystemTime::now())
}

fn find_maps(path: &Path) -> eyre::Result<Vec<PathBuf>> {
    if path.is_file() {
        return Ok(vec![path.to_owned()]);
    }
    let mut maps = Vec::new();
    for entry in walkdir::WalkDir::new(path) {
        let entry = entry.wrap_err_with(|| format!("walking {}", path.display()))?;
        let name = entry.file_name().to_string_lossy();
        if entry.file_type().is_file()
            && name.ends_with(".dmm")
            && !name.ends_with(".mapmanipout.dmm")
        {
            maps.push(entry.into_path());
        }
    }
    maps.sort();
    Ok(maps)
}

fn env_info(dme: &Path, type_path: Option<&str>) -> eyre::Result<ExitCode> {
    let env = Environment::load(dme)?;
    let stats = env.stats();
    println!("loaded {} in {:.2?}", dme.display(), env.load_time);
    println!("diagnostics: {}", env.diagnostics);
    println!(
        "types: {} (areas {}, turfs {}, objs {}, mobs {})",
        stats.types, stats.areas, stats.turfs, stats.objs, stats.mobs
    );
    println!(
        "default turf: {}, default area: {}",
        env.default_turf().as_deref().unwrap_or("(none)"),
        env.default_area().as_deref().unwrap_or("(none)")
    );
    match CodebaseConfig::for_dme(dme) {
        Some(config) => println!("codebase config: {}", config.name),
        None => println!("codebase config: none for this .dme"),
    }
    let Some(type_path) = type_path else {
        return Ok(ExitCode::SUCCESS);
    };
    let Some(ty) = env.find(type_path) else {
        bail!("no type {type_path} in this environment");
    };
    println!();
    println!("{type_path}");
    if let Some(parent) = env.parent(ty) {
        let parent = env.path(parent);
        println!(
            "  path parent: {}",
            if parent.is_empty() { "(root)" } else { parent }
        );
    }
    println!("  children: {}", env.children(ty).len());
    for name in env.var_names(ty) {
        let value = match env.type_var(ty, name) {
            sleepydmm_env::VarValue::Value(value) => sleepydmm_map::format_value(value),
            sleepydmm_env::VarValue::NotConstant => "(not constant)".to_owned(),
            sleepydmm_env::VarValue::Missing => continue,
        };
        println!("  {name} = {value}");
    }
    Ok(ExitCode::SUCCESS)
}

fn env_check(dme: &Path, maps: &Path, limit: usize) -> eyre::Result<ExitCode> {
    let env = Environment::load(dme)?;
    println!("loaded {} in {:.2?}", dme.display(), env.load_time);
    let paths = find_maps(maps)?;
    let mut loaded = Vec::new();
    for path in &paths {
        loaded.push(
            GridMap::from_file(path).wrap_err_with(|| format!("loading {}", path.display()))?,
        );
    }
    let start = std::time::Instant::now();
    let mut sprites = sleepydmm_env::SpriteAtlas::new(env.root_dir(), 4096);
    let prefabs = loaded
        .iter()
        .flat_map(|map| map.grid().tiles())
        .flat_map(|tile| &tile.prefabs);
    let report = sleepydmm_env::check_prefabs(&env, &mut sprites, prefabs);
    println!(
        "checked {} distinct prefabs from {} maps in {:.2?}: {} icon files, {} atlas pages",
        report.prefabs,
        paths.len(),
        start.elapsed(),
        sprites.icons().len(),
        sprites.atlas().pages().len()
    );
    println!(
        "drawn {}, no icon {}, placeholder {}",
        report.drawn,
        report.no_icon,
        report.placeholders()
    );

    let list = |title: String, items: Vec<String>| {
        println!("{title}");
        for item in items.iter().take(limit) {
            println!("  {item}");
        }
        if items.len() > limit {
            println!("  ... and {} more", items.len() - limit);
        }
    };
    let types = |types: &std::collections::BTreeSet<String>| {
        let mut text: Vec<&str> = types.iter().map(String::as_str).take(3).collect();
        if types.len() > 3 {
            text.push("...");
        }
        text.join(", ")
    };
    list(
        format!("unknown types: {}", report.unknown_types.len()),
        report.unknown_types.iter().cloned().collect(),
    );
    list(
        format!("missing or unreadable icons: {}", report.bad_icons.len()),
        report
            .bad_icons
            .iter()
            .map(|(icon, on)| format!("{icon} ({})", types(on)))
            .collect(),
    );
    list(
        format!("missing icon states: {}", report.missing_states.len()),
        report
            .missing_states
            .iter()
            .map(|((icon, state), on)| format!("{icon} \"{state}\" ({})", types(on)))
            .collect(),
    );
    list(
        format!("non-constant render vars: {}", report.not_constant.len()),
        report
            .not_constant
            .iter()
            .map(|(name, on)| format!("{name}: {} types ({})", on.len(), types(on)))
            .collect(),
    );
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_values_are_escaped_and_read_back() {
        let value = string_value(r#"say "hi" \o/"#);
        assert_eq!(value, Constant::string(r#"say \"hi\" \\o/"#));
        let written = sleepydmm_map::format_value(&value);
        assert_eq!(parse_value(&written).unwrap(), value);
    }

    #[test]
    fn type_paths_are_checked() {
        assert!(check_type_path("/obj/item").is_ok());
        assert!(check_type_path("obj/item").is_err());
        assert!(check_type_path("C:/Program Files/Git/obj").is_err());
    }
}
