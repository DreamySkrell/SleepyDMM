//! SleepyDMM GUI.
//!
//! ```text
//! sleepydmm-app [--dme <file.dme>] [--map <file.dmm>]...      open an environment and maps at start
//! sleepydmm-app --dme <file.dme> --map <file.dmm> --bench 5   vsync off; prints frame rates zoomed-to-fit and at 1:1, then exits
//! ```

mod app;
mod env_state;
mod filters;
mod inspector;
mod map_tab;
mod panel_text;
mod replace_base;
mod search_panel;
mod settings;
mod tree;

use std::path::PathBuf;

use eframe::egui;
use eyre::eyre;

/// The window's title, and the name of the folder in the user's app data that eframe and the
/// scratchpads keep their files in.
const APP_NAME: &str = "SleepyDMM";

struct Args {
    dme: Option<PathBuf>,
    maps: Vec<PathBuf>,
    bench_secs: Option<f32>,
}

fn parse_args() -> eyre::Result<Args> {
    let mut args = Args {
        dme: None,
        maps: Vec::new(),
        bench_secs: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--dme" => {
                args.dme = Some(it.next().ok_or_else(|| eyre!("--dme needs a path"))?.into())
            }
            "--map" => args
                .maps
                .push(it.next().ok_or_else(|| eyre!("--map needs a path"))?.into()),
            "--bench" => {
                let secs = it.next().ok_or_else(|| eyre!("--bench needs seconds"))?;
                args.bench_secs = Some(secs.parse()?);
            }
            other => return Err(eyre!("unknown argument {other}")),
        }
    }
    if args.bench_secs.is_some() && args.maps.is_empty() {
        return Err(eyre!("--bench needs --map"));
    }
    if !args.maps.is_empty() && args.dme.is_none() {
        return Err(eyre!("--map needs --dme"));
    }
    Ok(args)
}

fn main() -> eyre::Result<()> {
    let args = parse_args()?;

    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1600.0, 900.0]),
        ..Default::default()
    };
    if args.bench_secs.is_some() {
        options.wgpu_options.surface.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
    }

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::SleepyApp::new(
                &cc.egui_ctx,
                cc.storage,
                args.dme,
                args.maps,
                args.bench_secs.map(app::Bench::new),
            )))
        }),
    )
    .map_err(|e| eyre!("{e}"))
}
