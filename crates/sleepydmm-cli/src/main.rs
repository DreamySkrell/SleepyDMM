use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use eyre::WrapErr;
use sleepydmm_map::roundtrip::{RoundtripReport, roundtrip_file};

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
    },
}

fn main() -> eyre::Result<ExitCode> {
    match Cli::parse().command {
        Command::Roundtrip {
            path,
            write,
            verbose,
        } => roundtrip(&path, write, verbose),
        Command::EnvInfo { dme } => env_info(&dme),
    }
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

fn env_info(dme: &Path) -> eyre::Result<ExitCode> {
    let env = sleepydmm_env::Environment::load(dme)?;
    let stats = env.stats();
    println!("loaded {} in {:.2?}", dme.display(), env.load_time);
    println!("diagnostics: {}", env.diagnostics);
    println!(
        "types: {} (areas {}, turfs {}, objs {}, mobs {})",
        stats.types, stats.areas, stats.turfs, stats.objs, stats.mobs
    );
    Ok(ExitCode::SUCCESS)
}
