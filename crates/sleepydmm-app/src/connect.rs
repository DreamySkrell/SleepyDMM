//! The Autopipe and Autowire windows: what to run on, running it on the focused map, and what the
//! last run did.

use std::collections::BTreeSet;

use eframe::egui::{self, Color32};
use sleepydmm_core::autoconnect::{
    self, Choice, Outcome, PipeSkip, Plan, RouteOptions, Scope, Unresolved, WireOptions,
};
use sleepydmm_core::env::{CodebaseConfig, parse_color};
use sleepydmm_core::selection::Selection;
use sleepydmm_core::view::{AtomFilter, Visibility};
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

    /// Works out what the routing that is on would do on `tab`, the focused view, for
    /// the map to show. It is only worked out again when something it depends on changes.
    pub fn update_preview(&mut self, tab: Option<MapTab>, env: &EnvState, visibility: &Visibility) {
        for window in &mut self.0 {
            window.update_preview(tab.as_ref(), env, visibility);
        }
    }

    /// The routings to show on the focused view, if it shows `map`.
    pub fn previews(&self, map: DocId) -> Vec<&Plan> {
        self.0
            .iter()
            .filter_map(|window| window.preview.as_ref())
            .filter(|preview| preview.key.map == map)
            .map(|preview| &preview.plan)
            .collect()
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
    /// Also lay new pipes or cables.
    route: bool,
    /// What to lay where the selected pipes or cables don't tell: a pipe variant, or the marker
    /// type of a cable colour.
    route_choice: Option<String>,
    preview: Option<Preview>,
}

/// What routing would do, and what that was worked out from.
struct Preview {
    key: PreviewKey,
    plan: Plan,
}

#[derive(PartialEq)]
struct PreviewKey {
    map: DocId,
    revision: u64,
    tiles: Selection,
    visibility: u64,
    atom_filter: AtomFilter,
    skip: BTreeSet<String>,
    skip_variants: BTreeSet<String>,
    choice: Option<String>,
}

/// What the last run did.
struct Report {
    tool: Connect,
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
            route: false,
            route_choice: None,
            preview: None,
        }
    }

    /// True if the codebase config has rules for this window to route by.
    fn can_route(&self, config: &CodebaseConfig) -> bool {
        match self.tool {
            Connect::Pipes => config.autopipe.as_ref().is_some_and(|r| r.route.is_some()),
            Connect::Wires => config.autowire.as_ref().is_some_and(|r| r.route.is_some()),
        }
    }

    fn pipe_skip(&self) -> PipeSkip {
        PipeSkip {
            families: self.skip.clone(),
            variants: self.skip_variants.clone(),
        }
    }

    /// What the window's routing would do; `None` if the config has no rules for the tool.
    fn plan(
        &self,
        tab: &MapTab,
        env: &EnvState,
        config: &CodebaseConfig,
        scope: &Scope,
    ) -> Option<Plan> {
        let map = tab.doc.map();
        let choice = self.route_choice.clone();
        match self.tool {
            Connect::Pipes => config.autopipe.as_ref().map(|rules| {
                let options = RouteOptions { variant: choice };
                autoconnect::route(map, &env.env, rules, scope, &self.pipe_skip(), &options)
            }),
            Connect::Wires => config.autowire.as_ref().map(|rules| {
                let options = WireOptions { marker: choice };
                autoconnect::wire_route(map, &env.env, rules, scope, &self.skip, &options)
            }),
        }
    }

    fn update_preview(&mut self, tab: Option<&MapTab>, env: &EnvState, visibility: &Visibility) {
        let wanted = self.open && self.route && self.selection;
        let config = env
            .config
            .as_ref()
            .filter(|config| wanted && self.can_route(config));
        let (Some(config), Some(tab)) = (config, tab) else {
            self.preview = None;
            return;
        };
        if !tab.can_act_on_selection(None) {
            self.preview = None;
            return;
        }
        // Not while a drag is shaping the selection or editing the map: it can take a moment.
        if tab.view.tools.is_active() {
            return;
        }
        let key = PreviewKey {
            map: tab.map,
            revision: tab.doc.revision(),
            tiles: tab.view.tools.selection().clone(),
            visibility: visibility.generation(),
            atom_filter: tab.view.atom_filter().clone(),
            skip: self.skip.clone(),
            skip_variants: self.skip_variants.clone(),
            choice: self.route_choice.clone(),
        };
        if self.preview.as_ref().is_some_and(|old| old.key == key) {
            return;
        }
        let scope = Scope {
            tiles: Some(&key.tiles),
            visibility,
            atom_filter: &key.atom_filter,
        };
        let plan = self.plan(tab, env, config, &scope);
        self.preview = plan.map(|plan| Preview { key, plan });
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
                if self.can_route(config) {
                    self.route_options_ui(ui, tab.as_deref_mut(), config);
                    ui.separator();
                }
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
            self.preview = None;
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

    /// Whether to route, with which pipes, and what that would do.
    fn route_options_ui(
        &mut self,
        ui: &mut egui::Ui,
        tab: Option<&mut MapTab>,
        config: &CodebaseConfig,
    ) {
        let (label, help) = match self.tool {
            Connect::Pipes => (
                "Route new pipes",
                "Also lay pipes on the selected tiles that join its vents, scrubbers and open pipe \
                 ends, one network per kind of pipe.",
            ),
            Connect::Wires => (
                "Route new cables",
                "Also lay cables of one colour on the selected tiles that join its APCs and open \
                 cable ends into one network.",
            ),
        };
        let ticked = ui.checkbox(&mut self.route, label).on_hover_text(format!(
            "{help} What will be connected is outlined on the map, and the new pieces shown, \
             before Run lays them."
        ));
        if ticked.changed() && self.route {
            self.selection = true;
        }
        if !self.route {
            return;
        }
        if !self.selection {
            ui.weak("Routing works on a selection.");
            return;
        }
        let Some(preview) = &self.preview else {
            ui.weak("Select the tiles to route in.");
            return;
        };
        let plan = &preview.plan;
        // What can be laid, as (key, label).
        let (title, laid, missing): (_, Vec<(String, String)>, _) = match self.tool {
            Connect::Pipes => (
                "New pipes:",
                config.autopipe.as_ref().map_or_else(Vec::new, |rules| {
                    rules
                        .variants
                        .iter()
                        .map(|v| (v.clone(), v.clone()))
                        .collect()
                }),
                "Choose which pipes to lay.",
            ),
            Connect::Wires => (
                "New cables:",
                self.choices
                    .iter()
                    .flatten()
                    .map(|c| (c.key.clone(), c.label.clone()))
                    .collect(),
                "Choose which cables to lay.",
            ),
        };
        let found = plan.found.as_ref();
        ui.horizontal_wrapped(|ui| {
            ui.label(title);
            let chosen = found.or(self.route_choice.as_ref()).cloned();
            for (key, label) in laid {
                let radio = egui::RadioButton::new(chosen.as_ref() == Some(&key), label);
                if ui
                    .add_enabled(found.is_none(), radio)
                    .on_disabled_hover_text("As those selected are")
                    .clicked()
                {
                    self.route_choice = Some(key);
                }
            }
        });
        ui.label(format!("To connect: {}", plan.targets.len()));
        if plan.needs_choice {
            ui.colored_label(ui.visuals().warn_fg_color, missing);
        }
        places(
            ui,
            "Won't be connected",
            "preview",
            &plan.outcome.unresolved,
            tab.filter(|tab| tab.map == preview.key.map),
        );
    }

    /// Why Run can't be pressed, if it can't.
    fn blocked(&self, tab: Option<&MapTab>, config: &CodebaseConfig) -> Option<&'static str> {
        let Some(tab) = tab else {
            return Some("Open a map first");
        };
        if self.selection && !tab.can_act_on_selection(None) {
            return Some("Select several tiles first");
        }
        if self.route && self.can_route(config) {
            if !self.selection {
                return Some("Routing works on a selection");
            }
            if self.preview.as_ref().is_some_and(|p| p.plan.needs_choice) {
                return Some(match self.tool {
                    Connect::Pipes => "Choose which pipes to lay",
                    Connect::Wires => "Choose which cables to lay",
                });
            }
        }
        // The cable ticks are about markers only, so routing has work without them.
        let routing = self.tool == Connect::Wires && self.route && self.can_route(config);
        let none = !routing
            && self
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
        let outcome = if self.route && self.can_route(config) {
            self.plan(tab, env, config, &scope).map(|plan| plan.outcome)
        } else {
            match self.tool {
                Connect::Pipes => config.autopipe.as_ref().map(|rules| {
                    autoconnect::autopipe(map, &env.env, rules, &scope, &self.pipe_skip())
                }),
                Connect::Wires => config
                    .autowire
                    .as_ref()
                    .map(|rules| autoconnect::autowire(map, &env.env, rules, &scope, &self.skip)),
            }
        };
        let Some(mut outcome) = outcome else {
            return Err(format!(
                "This codebase has no config for {}",
                self.tool.name()
            ));
        };
        let transaction = std::mem::take(&mut outcome.transaction);
        if let Some(error) = edit_error(tab.doc.apply(self.tool.name(), transaction)) {
            return Err(error);
        }
        Ok(Report {
            tool: self.tool,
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
        let outcome = &self.outcome;
        ui.label(format!("Replaced: {}", outcome.replaced));
        if outcome.removed > 0 {
            ui.label(format!("Removed as redundant: {}", outcome.removed));
        }
        if outcome.laid > 0 || outcome.reshaped > 0 {
            match self.tool {
                Connect::Pipes => {
                    ui.label(format!("Pipes laid: {}", outcome.laid));
                    ui.label(format!("Pipes reshaped to join: {}", outcome.reshaped));
                }
                Connect::Wires => {
                    ui.label(format!("Cables laid: {}", outcome.laid));
                }
            }
        }
        if outcome.hidden > 0 {
            ui.label(format!("Left alone because hidden: {}", outcome.hidden));
        }
        places(
            ui,
            "To check",
            "report",
            &outcome.unresolved,
            tab.filter(|tab| tab.map == self.map),
        );
    }
}

/// Atoms left for the mapper, as links that jump to them while `tab` shows their map. Nothing if
/// there are none.
fn places(
    ui: &mut egui::Ui,
    title: &str,
    id: &str,
    left: &[Unresolved],
    mut tab: Option<&mut MapTab>,
) {
    if left.is_empty() {
        return;
    }
    ui.label(format!("{title}: {}", left.len()));
    let height = ui.text_style_height(&egui::TextStyle::Body);
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(if id == "preview" { 100.0 } else { 240.0 })
        .show_rows(ui, height, left.len(), |ui, rows| {
            for left in &left[rows] {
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
        });
}
