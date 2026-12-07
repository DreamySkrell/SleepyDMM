//! The Mapmanip window: the focused map's mapmanip config (`x.jsonc` beside `x.dmm`), its checks,
//! and a preview of what it could make in game, drawn over the map (`DESIGN.md`, "Mapmanip").
//!
//! The preview belongs to one map. While it is shown, every view of that map draws it, and the
//! map is locked: it can't be edited until the preview stops. Runs happen on a worker thread; a
//! new one starts when the seed, the pins, the config or an open submaps file changes.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;
use sleepydmm_core::Document;
use sleepydmm_core::map::{Coord3, GridMap};
use sleepydmm_core::mapmanip::{
    self, Insertion, Job, Manipulation, MapmanipError, Options, Outcome, Picks, Problem,
};
use sleepydmm_core::workspace::{DocId, Workspace};

use crate::env_state::{EnvState, file_name};
use crate::map_tab::{ManipShown, MapTab, MapView, is_same_file};

pub const NAME: &str = "Mapmanip";
pub const HELP: &str = "Preview the submaps the focused map's mapmanip config (.jsonc) inserts in \
                        game, drawn over the map";
/// Why a previewed map refuses edits.
const LOCK_REASON: &str = "the map can't be edited while its mapmanip preview is shown (stop it \
                           in Tools > Mapmanip, or the status bar)";
/// How often the config file is looked at for changes.
const CONFIG_POLL: Duration = Duration::from_secs(1);
const LIST_HEIGHT: f32 = 260.0;

/// The window, and the preview it controls.
pub struct MapmanipWindow {
    open: bool,
    seed: u64,
    seed_text: String,
    picks: Picks,
    outlines: bool,
    /// The config of the map the window is about, and its checks.
    about: Option<About>,
    preview: Option<Preview>,
    /// Counts results shown, so views know when to redraw.
    generation: u64,
}

/// A map's config, as last read.
struct About {
    doc: DocId,
    map_path: PathBuf,
    config_path: PathBuf,
    /// When the config file was last changed, to read it again when it changes.
    modified: Option<SystemTime>,
    checked_at: Instant,
    /// Counts reads, so a changed config is run again.
    read: u64,
    config: Result<Vec<Manipulation>, String>,
    problems: Vec<Problem>,
}

/// A preview, shown over its map.
struct Preview {
    doc: DocId,
    shown: Option<Shown>,
    /// What the last run started was made from: a new one starts when this changes.
    key: Option<Key>,
    job: Option<Receiver<Result<Outcome, MapmanipError>>>,
    error: Option<String>,
}

struct Shown {
    outcome: Outcome,
    generation: u64,
    /// For the views: each inserted submap's corners and label.
    regions: Vec<(Coord3, Coord3, String)>,
}

/// What a run depends on.
#[derive(Clone, PartialEq)]
struct Key {
    seed: u64,
    picks: Picks,
    read: u64,
    map_revision: u64,
    /// Open submaps files and their revisions.
    open: Vec<(DocId, u64)>,
}

/// What the window asks of the rest of the editor.
pub enum Action {
    /// Show the region (corners) of the previewed map.
    Show(Coord3, Coord3),
    /// Open the source of the preview's insertion with this index.
    Source(usize),
}

impl Default for MapmanipWindow {
    fn default() -> MapmanipWindow {
        MapmanipWindow {
            open: false,
            seed: 1,
            seed_text: "1".to_owned(),
            picks: Picks::new(),
            outlines: true,
            about: None,
            preview: None,
            generation: 0,
        }
    }
}

impl MapmanipWindow {
    pub fn open(&mut self) {
        self.open = true;
    }

    /// The map whose preview is shown, if one is.
    pub fn previewed(&self) -> Option<DocId> {
        self.preview.as_ref().map(|p| p.doc)
    }

    /// The preview of `doc` for its views to draw, if it has one to show.
    pub fn shown(&self, doc: DocId) -> Option<ManipShown<'_>> {
        let preview = self.preview.as_ref().filter(|p| p.doc == doc)?;
        let shown = preview.shown.as_ref()?;
        Some(ManipShown {
            map: &shown.outcome.map,
            generation: shown.generation,
            regions: &shown.regions,
            outlines: self.outlines,
        })
    }

    /// The submaps file and region (corners) the preview's insertion `index` came from.
    pub fn source(&self, index: usize) -> Option<(PathBuf, Coord3, Coord3)> {
        let shown = self.preview.as_ref()?.shown.as_ref()?;
        let insertion = shown.outcome.inserted.get(index)?;
        let (a, b) = insertion.source_region();
        Some((insertion.inserted.submaps_dmm.clone(), a, b))
    }

    /// Stops the preview and unlocks its map.
    pub fn stop(&mut self, workspace: &mut Workspace<MapView>) {
        if let Some(preview) = self.preview.take()
            && let Some(doc) = workspace.doc_mut(preview.doc)
        {
            doc.set_lock(None);
        }
    }

    /// Starts showing a preview of `doc`: locks it, after ending any stroke in its views and
    /// putting down floating (pasted or moved) selections, which are edits still to make.
    fn start(&mut self, workspace: &mut Workspace<MapView>, doc: DocId) {
        self.stop(workspace);
        for view in workspace.views_of(doc) {
            if let Some(tab) = workspace.tab_mut(view) {
                tab.state.tools.end_stroke(tab.doc);
                tab.state.tools.deselect(tab.doc);
            }
        }
        let Some(document) = workspace.doc_mut(doc) else {
            return;
        };
        document.set_lock(Some(LOCK_REASON.to_owned()));
        self.preview = Some(Preview {
            doc,
            shown: None,
            key: None,
            job: None,
            error: None,
        });
    }

    /// Takes in finished runs and starts new ones as needed. Call every frame, before the views
    /// are drawn.
    pub fn update(&mut self, ctx: &egui::Context, workspace: &mut Workspace<MapView>) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        if workspace.doc(preview.doc).is_none() {
            // Its map was closed.
            self.preview = None;
            return;
        }
        if let Some(job) = &preview.job {
            match job.try_recv() {
                Ok(Ok(outcome)) => {
                    self.generation += 1;
                    preview.shown = Some(Shown::new(outcome, self.generation));
                    preview.error = None;
                    preview.job = None;
                }
                Ok(Err(error)) => {
                    preview.error = Some(error.to_string());
                    preview.job = None;
                }
                Err(TryRecvError::Disconnected) => {
                    preview.error = Some("the run stopped unexpectedly".to_owned());
                    preview.job = None;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(30));
                    return;
                }
            }
        }
        let Some(about) = self.about.as_ref().filter(|a| a.doc == preview.doc) else {
            return;
        };
        let Ok(config) = &about.config else {
            return;
        };
        let Some(doc) = workspace.doc(preview.doc) else {
            return;
        };
        let dir = about.map_path.parent().unwrap_or(Path::new("."));
        let files = mapmanip::submaps_files(dir, config);
        let open: Vec<(DocId, &Document, &Path)> = files
            .iter()
            .filter_map(|file| {
                let (id, doc) = workspace.docs().find(|(_, d)| is_same_file(d, file))?;
                Some((id, doc, file.as_path()))
            })
            .collect();
        // Not in the middle of a stroke on a submaps file: when it ends.
        if open.iter().any(|(_, d, _)| d.is_editing()) {
            return;
        }
        let key = Key {
            seed: self.seed,
            picks: self.picks.clone(),
            read: about.read,
            map_revision: doc.revision(),
            open: open.iter().map(|(id, d, _)| (*id, d.revision())).collect(),
        };
        if preview.key.as_ref() == Some(&key) {
            return;
        }
        let open_maps: Vec<(&Path, &GridMap)> =
            open.iter().map(|(_, d, p)| (*p, d.map())).collect();
        let options = Options {
            seed: self.seed,
            picks: self.picks.clone(),
            open: open_maps,
            skip_orientation: true,
        };
        let job = Job::new(doc.map(), dir, config, &options);
        let (send, receive) = mpsc::channel();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(job.run());
            repaint.request_repaint();
        });
        preview.job = Some(receive);
        preview.key = Some(key);
    }

    /// Reads the config of the map the window is about, if that map changed or the file did.
    fn refresh(&mut self, workspace: &Workspace<MapView>, env: &EnvState, doc: Option<DocId>) {
        let Some(id) = doc else {
            self.about = None;
            return;
        };
        let Some(map_path) = workspace
            .doc(id)
            .and_then(|d| d.path())
            .map(Path::to_path_buf)
        else {
            self.about = None;
            return;
        };
        if let Some(about) = &mut self.about
            && about.doc == id
            && about.map_path == map_path
        {
            if about.checked_at.elapsed() < CONFIG_POLL {
                return;
            }
            about.checked_at = Instant::now();
            if modified(&about.config_path) == about.modified {
                return;
            }
        }
        let read = self.about.as_ref().map_or(0, |a| a.read + 1);
        let config_path = mapmanip::config_path(&map_path);
        let modified = modified(&config_path);
        let config = if config_path.exists() {
            mapmanip::read_config(&config_path).map_err(|e| e.to_string())
        } else {
            Err(format!(
                "{} has no config ({})",
                file_name(&map_path),
                file_name(&config_path)
            ))
        };
        let problems = match (&config, workspace.doc(id)) {
            (Ok(config), Some(doc)) => {
                let dir = map_path.parent().unwrap_or(Path::new("."));
                let open: Vec<(&Path, &GridMap)> = workspace
                    .docs()
                    .filter_map(|(_, d)| Some((d.path()?, d.map())))
                    .collect();
                let known = |path: &str| env.env.find(path).is_some();
                mapmanip::check(doc.map(), dir, config, &open, Some(&known))
            }
            _ => Vec::new(),
        };
        self.about = Some(About {
            doc: id,
            map_path,
            config_path,
            modified,
            checked_at: Instant::now(),
            read,
            config,
            problems,
        });
    }

    /// Shows the window if it is open. `focused` is the focused map: the window is about it,
    /// unless a preview is shown, which it is about instead.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        workspace: &mut Workspace<MapView>,
        env: &EnvState,
        focused: Option<DocId>,
    ) -> Option<Action> {
        if !self.open {
            return None;
        }
        let doc = self.preview.as_ref().map(|p| p.doc).or(focused);
        self.refresh(workspace, env, doc);
        let mut open = true;
        let mut action = None;
        egui::Window::new(NAME)
            .open(&mut open)
            .resizable(false)
            .default_pos([360.0, 100.0])
            .show(ctx, |ui| {
                ui.set_width(380.0);
                ui.label(HELP);
                ui.separator();
                action = self.contents(ui, workspace);
            });
        if !open {
            self.open = false;
            self.stop(workspace);
        }
        action
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        workspace: &mut Workspace<MapView>,
    ) -> Option<Action> {
        let Some(about) = &self.about else {
            ui.weak("Open a map that has a mapmanip config.");
            return None;
        };
        ui.horizontal(|ui| {
            ui.label("Config:");
            ui.monospace(file_name(&about.config_path))
                .on_hover_text(about.config_path.display().to_string());
        });
        let config = match &about.config {
            Ok(config) => config,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return None;
            }
        };
        for (n, manipulation) in config.iter().enumerate() {
            ui.label(format!("{}. {}", n + 1, mapmanip::describe(manipulation)));
        }
        if about.problems.is_empty() {
            ui.weak("Checks: no problems found.");
        } else {
            for problem in &about.problems {
                ui.colored_label(ui.visuals().error_fg_color, &problem.message);
            }
        }
        ui.separator();

        let doc = about.doc;
        let previewing = self.preview.is_some();
        ui.horizontal(|ui| {
            if previewing {
                if ui
                    .button("Stop Preview")
                    .on_hover_text("Stop showing the preview, and edit the map again")
                    .clicked()
                {
                    self.stop(workspace);
                }
            } else if ui
                .button("Preview")
                .on_hover_text(
                    "Show the map as the config could leave it, over the map. The map can't be \
                     edited while it is shown",
                )
                .clicked()
            {
                self.start(workspace, doc);
            }
            if ui
                .add_enabled(previewing, egui::Button::new("Regenerate"))
                .on_hover_text("Run it again with a new seed: other submaps, where not pinned")
                .clicked()
            {
                self.set_seed(random_seed());
            }
            ui.label("Seed:");
            let edit = ui.add(egui::TextEdit::singleline(&mut self.seed_text).desired_width(150.0));
            if edit.changed()
                && let Ok(seed) = self.seed_text.trim().parse::<u64>()
            {
                self.seed = seed;
            }
            edit.on_hover_text("The same seed (and pins) gives the same result");
        });
        ui.checkbox(&mut self.outlines, "Outline the inserted submaps");
        let preview = self.preview.as_ref()?;
        if preview.job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Running...");
            });
        }
        if let Some(error) = &preview.error {
            ui.colored_label(ui.visuals().error_fg_color, format!("Failed: {error}"));
        }
        let shown = preview.shown.as_ref()?;
        for skipped in &shown.outcome.skipped {
            ui.weak(format!(
                "Not shown: {skipped} (a preview over the map can't turn it)"
            ));
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(format!(
                "Submaps inserted: {}",
                shown.outcome.inserted.len()
            ));
            if !self.picks.is_empty() && ui.button("Clear Pins").clicked() {
                self.picks.clear();
            }
        });
        let mut action = None;
        let mut pin = None;
        egui::ScrollArea::vertical()
            .id_salt("mapmanip insertions")
            .max_height(LIST_HEIGHT)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for (index, insertion) in shown.outcome.inserted.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let pinned = self.picks.contains_key(&insertion.pick_key());
                        if let Some(choice) = variant_menu(ui, index, insertion, pinned) {
                            pin = Some((insertion.pick_key(), choice));
                        }
                        let (a, b) = insertion.region();
                        if ui
                            .small_button("Show")
                            .on_hover_text("Show it on the map")
                            .clicked()
                        {
                            action = Some(Action::Show(a, b));
                        }
                        if ui
                            .small_button("Source")
                            .on_hover_text("Open the submaps file it came from, and show it there")
                            .clicked()
                        {
                            action = Some(Action::Source(index));
                        }
                    });
                }
            });
        match pin {
            Some((key, Some(at))) => {
                self.picks.insert(key, at);
            }
            Some((key, None)) => {
                self.picks.remove(&key);
            }
            None => {}
        }
        action
    }

    fn set_seed(&mut self, seed: u64) {
        self.seed = seed;
        self.seed_text = seed.to_string();
    }
}

impl Shown {
    fn new(outcome: Outcome, generation: u64) -> Shown {
        let regions = outcome
            .inserted
            .iter()
            .map(|insertion| {
                let (a, b) = insertion.region();
                (
                    a,
                    b,
                    format!("{} {}", insertion.short_name(), insertion.variant_label()),
                )
            })
            .collect();
        Shown {
            outcome,
            generation,
            regions,
        }
    }
}

/// An insertion's name and the menu of its variants. Returns a pick: a variant's corner to pin,
/// or `None` to unpin (Random).
fn variant_menu(
    ui: &mut egui::Ui,
    index: usize,
    insertion: &Insertion,
    pinned: bool,
) -> Option<Option<Coord3>> {
    let at = insertion.inserted.at;
    ui.label(format!("{} at {}, {}", insertion.short_name(), at.x, at.y))
        .on_hover_text(&insertion.inserted.marker_insert);
    let text = if pinned {
        format!("{} (pinned)", insertion.variant_label())
    } else {
        insertion.variant_label()
    };
    let mut picked = None;
    egui::ComboBox::from_id_salt(("mapmanip variant", index))
        .selected_text(text)
        .show_ui(ui, |ui| {
            if ui
                .selectable_label(!pinned, "Random")
                .on_hover_text("Let each run pick")
                .clicked()
            {
                picked = Some(None);
            }
            let count = insertion.choices.len();
            for (n, variant) in insertion.choices.iter().enumerate() {
                let mut label = format!("{}/{count} at {}, {}", n + 1, variant.at.x, variant.at.y);
                if variant.weight != 1 {
                    label.push_str(&format!(", weight {}", variant.weight));
                }
                if let Some(id) = &variant.singleton_id {
                    label.push_str(&format!(", singleton {id}"));
                }
                let current = pinned && n == insertion.variant;
                if ui
                    .selectable_label(current, label)
                    .on_hover_text("Pin it: every run puts this one here")
                    .clicked()
                {
                    picked = Some(Some(variant.at));
                }
            }
        });
    picked
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// A seed from the clock.
fn random_seed() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(SystemTime::now()) % 1_000_000_000
}

/// Shows a region of the map in `tab`: its middle, flashing, with the region selected.
pub fn reveal(tab: &mut MapTab, a: Coord3, b: Coord3) {
    let middle = Coord3::new((a.x + b.x) / 2, (a.y + b.y) / 2, a.z);
    tab.focus(middle);
    tab.view
        .tools
        .select(tab.doc, sleepydmm_core::selection::Selection::rect(a, b));
}
