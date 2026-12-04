//! The Autopipe and Autowire windows: what to run on, running it on the focused map, and what the
//! last run did.

use std::collections::BTreeSet;

use eframe::egui::{self, Color32};
use sleepydmm_core::autoconnect::{self, Choice, Outcome, PipeSkip, Scope};
use sleepydmm_core::env::{CodebaseConfig, parse_color};
use sleepydmm_core::view::Visibility;
use sleepydmm_core::workspace::DocId;

use crate::env_state::EnvState;
use crate::map_tab::{MapTab, edit_error};

/// The two tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connect {
    Pipes,
    Wires,
}

impl Connect {
    pub const ALL: [Connect; 2] = [Connect::Pipes, Connect::Wires];

    pub fn name(self) -> &'static str {
        match self {
            Connect::Pipes => "Autopipe",
            Connect::Wires => "Autowire",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            Connect::Pipes => "Give 4-way manifolds the pipe shape their neighbours call for",
            Connect::Wires => "Replace autowire cables with the cables their neighbours call for",
        }
    }

    /// True if the codebase config has this tool's rules.
    pub fn is_configured(self, env: &EnvState) -> bool {
        env.config.as_ref().is_some_and(|config| match self {
            Connect::Pipes => config.autopipe.is_some(),
            Connect::Wires => config.autowire.is_some(),
        })
    }
}

/// The windows of both tools. Their choices last until the environment is closed.
pub struct Windows([Window; 2]);

impl Default for Windows {
    fn default() -> Windows {
        Windows(Connect::ALL.map(Window::new))
    }
}

impl Windows {
    /// Opens the tool's window, set to run on the selection or on the whole map.
    pub fn open(&mut self, tool: Connect, selection: bool) {
        for window in self.0.iter_mut().filter(|w| w.tool == tool) {
            window.open = true;
            window.selection = selection;
        }
    }

    /// Shows the open windows, which act on `tab`, the focused one. Returns the error of a run
    /// that failed.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        mut tab: Option<MapTab>,
        env: &EnvState,
        visibility: &Visibility,
    ) -> Option<String> {
        let mut error = None;
        for window in &mut self.0 {
            error = window.show(ctx, tab.as_mut(), env, visibility).or(error);
        }
        error
    }
}

struct Window {
    tool: Connect,
    open: bool,
    /// Run on the selected tiles rather than the whole map.
    selection: bool,
    /// The pipe families, or the cable marker types, that are unticked.
    skip: BTreeSet<String>,
    /// The pipe variants that are unticked.
    skip_variants: BTreeSet<String>,
    /// What can be ticked; read from the codebase when first shown.
    choices: Option<Vec<Choice>>,
    report: Option<Report>,
}

/// What the last run did.
struct Report {
    map: DocId,
    outcome: Outcome,
}

impl Window {
    fn new(tool: Connect) -> Window {
        Window {
            tool,
            open: false,
            selection: false,
            skip: BTreeSet::new(),
            skip_variants: BTreeSet::new(),
            choices: None,
            report: None,
        }
    }

    fn show(
        &mut self,
        ctx: &egui::Context,
        mut tab: Option<&mut MapTab>,
        env: &EnvState,
        visibility: &Visibility,
    ) -> Option<String> {
        if !self.open {
            return None;
        }
        let config = env
            .config
            .as_ref()
            .filter(|_| self.tool.is_configured(env))?;
        let mut open = true;
        let mut error = None;
        egui::Window::new(self.tool.name())
            .open(&mut open)
            .resizable(false)
            .default_pos([360.0, 100.0])
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(self.tool.help());
                ui.separator();
                self.scope_options(ui, tab.as_deref());
                ui.separator();
                self.kind_options(ui, env, config);
                ui.separator();
                let blocked = self.blocked(tab.as_deref(), config);
                let run = ui
                    .add_enabled(blocked.is_none(), egui::Button::new("Run"))
                    .on_disabled_hover_text(blocked.unwrap_or_default());
                if run.clicked()
                    && let Some(tab) = tab.as_deref_mut()
                {
                    match self.run(tab, env, config, visibility) {
                        Ok(report) => self.report = Some(report),
                        Err(failed) => error = Some(failed),
                    }
                }
                if let Some(report) = &self.report {
                    ui.separator();
                    report.show(ui, tab);
                }
            });
        if !open {
            self.open = false;
            self.report = None;
        }
        error
    }

    fn scope_options(&mut self, ui: &mut egui::Ui, tab: Option<&MapTab>) {
        let selected = tab.map_or(0, |tab| tab.selected());
        ui.horizontal(|ui| {
            ui.label("Run on:");
            let label = match selected {
                0 | 1 => "Selection".to_owned(),
                tiles => format!("Selection ({tiles} tiles)"),
            };
            ui.radio_value(&mut self.selection, true, label);
            ui.radio_value(&mut self.selection, false, "Whole map")
                .on_hover_text("Every z-level");
        });
    }

    /// The checkboxes of what to run for.
    fn kind_options(&mut self, ui: &mut egui::Ui, env: &EnvState, config: &CodebaseConfig) {
        let tool = self.tool;
        let choices = self.choices.get_or_insert_with(|| match tool {
            Connect::Pipes => config.autopipe.as_ref().map_or_else(Vec::new, |rules| {
                autoconnect::pipe_families(&env.env, rules)
            }),
            Connect::Wires => config.autowire.as_ref().map_or_else(Vec::new, |rules| {
                autoconnect::cable_markers(&env.env, rules)
            }),
        });
        ui.horizontal(|ui| {
            ui.label(match tool {
                Connect::Pipes => "Pipes:",
                Connect::Wires => "Cables:",
            });
            if ui.small_button("All").clicked() {
                self.skip.clear();
            }
            if ui.small_button("None").clicked() {
                self.skip = choices.iter().map(|c| c.key.clone()).collect();
            }
        });
        egui::Grid::new(("connect kinds", tool.name()))
            .num_columns(3)
            .min_col_width(95.0)
            .show(ui, |ui| {
                for (index, choice) in choices.iter().enumerate() {
                    ui.horizontal(|ui| {
                        tick(ui, &mut self.skip, &choice.key, &choice.label);
                        let color = choice.color.as_deref().and_then(parse_color);
                        if let Some([r, g, b]) = color {
                            let size = egui::Vec2::splat(ui.spacing().icon_width_inner);
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            ui.painter()
                                .rect_filled(rect, 2.0, Color32::from_rgb(r, g, b));
                        }
                    });
                    if index % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
        if let (Connect::Pipes, Some(rules)) = (tool, &config.autopipe) {
            ui.horizontal(|ui| {
                ui.label("Markers:");
                for variant in &rules.variants {
                    tick(ui, &mut self.skip_variants, variant, variant);
                }
            });
        }
    }

    /// Why Run can't be pressed, if it can't.
    fn blocked(&self, tab: Option<&MapTab>, config: &CodebaseConfig) -> Option<&'static str> {
        let Some(tab) = tab else {
            return Some("Open a map first");
        };
        if self.selection && !tab.can_act_on_selection(None) {
            return Some("Select several tiles first");
        }
        let none = self
            .choices
            .as_ref()
            .is_some_and(|all| all.iter().all(|c| self.skip.contains(&c.key)));
        let no_variant = self.tool == Connect::Pipes
            && config.autopipe.as_ref().is_some_and(|rules| {
                rules
                    .variants
                    .iter()
                    .all(|v| self.skip_variants.contains(v))
            });
        (none || no_variant).then_some("Nothing is ticked")
    }

    /// Runs the tool on the tab's map as one undo step. Markers the view hides are left alone.
    fn run(
        &self,
        tab: &mut MapTab,
        env: &EnvState,
        config: &CodebaseConfig,
        visibility: &Visibility,
    ) -> Result<Report, String> {
        tab.view.tools.end_stroke(tab.doc);
        let scope = Scope {
            tiles: self.selection.then(|| tab.view.tools.selection()),
            visibility,
            atom_filter: tab.view.atom_filter(),
        };
        let map = tab.doc.map();
        let mut outcome = match (self.tool, &config.autopipe, &config.autowire) {
            (Connect::Pipes, Some(rules), _) => {
                let skip = PipeSkip {
                    families: self.skip.clone(),
                    variants: self.skip_variants.clone(),
                };
                autoconnect::autopipe(map, &env.env, rules, &scope, &skip)
            }
            (Connect::Wires, _, Some(rules)) => {
                autoconnect::autowire(map, &env.env, rules, &scope, &self.skip)
            }
            _ => {
                return Err(format!(
                    "This codebase has no config for {}",
                    self.tool.name()
                ));
            }
        };
        let transaction = std::mem::take(&mut outcome.transaction);
        if let Some(error) = edit_error(tab.doc.apply(self.tool.name(), transaction)) {
            return Err(error);
        }
        Ok(Report {
            map: tab.map,
            outcome,
        })
    }
}

/// A checkbox that is ticked unless `key` is in `skip`.
fn tick(ui: &mut egui::Ui, skip: &mut BTreeSet<String>, key: &str, label: &str) {
    let mut ticked = !skip.contains(key);
    if ui.checkbox(&mut ticked, label).changed() {
        if ticked {
            skip.remove(key);
        } else {
            skip.insert(key.to_owned());
        }
    }
}

impl Report {
    /// Its places can be jumped to while `tab`, the focused one, shows its map.
    fn show(&self, ui: &mut egui::Ui, tab: Option<&mut MapTab>) {
        let mut tab = tab.filter(|tab| tab.map == self.map);
        let outcome = &self.outcome;
        ui.label(format!("Replaced: {}", outcome.replaced));
        if outcome.removed > 0 {
            ui.label(format!("Removed as redundant: {}", outcome.removed));
        }
        if outcome.hidden > 0 {
            ui.label(format!("Left alone because hidden: {}", outcome.hidden));
        }
        if outcome.unresolved.is_empty() {
            return;
        }
        ui.label(format!("To check: {}", outcome.unresolved.len()));
        let height = ui.text_style_height(&egui::TextStyle::Body);
        egui::ScrollArea::vertical().max_height(240.0).show_rows(
            ui,
            height,
            outcome.unresolved.len(),
            |ui, rows| {
                for left in &outcome.unresolved[rows] {
                    let at = left.coord;
                    let label = format!("{}, {}, {}: {}", at.x, at.y, at.z, left.problem);
                    let link = ui
                        .add_enabled(tab.is_some(), egui::Link::new(label))
                        .on_hover_text(&left.path);
                    if link.clicked()
                        && let Some(tab) = &mut tab
                    {
                        tab.focus(at);
                    }
                }
            },
        );
    }
}
