//! SleepyDMM GUI.
//!
//! ```text
//! sleepydmm-app [--dme <file.dme>] [--map <file.dmm>]...      open an environment and maps at start
//! sleepydmm-app --dme <file.dme> --map <file.dmm> --bench 5   vsync off; prints frame rates zoomed-to-fit and at 1:1, then exits
//! ```

// Release builds are GUI programs: no console window opens with them. See `attach_console`.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod access_view;
mod app;
mod connect;
mod decals;
mod env_state;
mod filters;
mod inspector;
mod loading_screen;
mod map_tab;
mod mapmanip;
mod panel_text;
mod replace_base;
mod search_panel;
mod settings;
mod shell;
mod theme;
mod tile_inspector;
mod tree;
mod unknown_types;
mod update;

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

/// A GUI program has no console, so when started from a terminal, borrow that terminal's: argument
/// errors and `--bench` results then still show. Started from Explorer there is none, and this
/// does nothing.
#[cfg(windows)]
fn attach_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
    }
    // SAFETY: a plain Win32 call with no pointers. It fails harmlessly if there is no parent
    // console, or if this process already has one (debug builds).
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn main() -> eyre::Result<()> {
    #[cfg(windows)]
    attach_console();
    let args = parse_args()?;

    let mut viewport = egui::ViewportBuilder::default().with_inner_size([1600.0, 900.0]);
    if let Some(icon) = loading_screen::window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    if args.bench_secs.is_some() {
        options.wgpu_options.surface.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
    }

    eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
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
