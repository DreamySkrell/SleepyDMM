//! Autopipe and autowire in the editor: running them on the focused map, and the report of what a
//! run did.

use eframe::egui;
use sleepydmm_core::autoconnect::{self, Outcome, Scope};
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

/// A run to make.
#[derive(Debug, Clone, Copy)]
pub struct Request {
    pub tool: Connect,
    /// On the selected tiles rather than the whole map.
    pub selection: bool,
}

/// What the last run did, shown until closed.
pub struct Report {
    tool: Connect,
    map: DocId,
    outcome: Outcome,
}

/// Runs the tool on the tab's map as one undo step. Markers the view hides are left alone.
pub fn run(
    tab: &mut MapTab,
    env: &EnvState,
    visibility: &Visibility,
    request: Request,
) -> Result<Report, String> {
    let tool = request.tool;
    let Some(config) = env.config.as_ref().filter(|_| tool.is_configured(env)) else {
        return Err(format!("This codebase has no config for {}", tool.name()));
    };
    tab.view.tools.end_stroke(tab.doc);
    let scope = Scope {
        tiles: request.selection.then(|| tab.view.tools.selection()),
        visibility,
        atom_filter: tab.view.atom_filter(),
    };
    let map = tab.doc.map();
    let mut outcome = match (tool, &config.autopipe, &config.autowire) {
        (Connect::Pipes, Some(rules), _) => autoconnect::autopipe(map, &env.env, rules, &scope),
        (Connect::Wires, _, Some(rules)) => autoconnect::autowire(map, &env.env, rules, &scope),
        _ => unreachable!("checked above"),
    };
    let transaction = std::mem::take(&mut outcome.transaction);
    if let Some(error) = edit_error(tab.doc.apply(tool.name(), transaction)) {
        return Err(error);
    }
    Ok(Report {
        tool,
        map: tab.map,
        outcome,
    })
}

impl Report {
    /// Shows the report; false once it is closed. Its places can be jumped to while `tab`, the
    /// focused one, shows its map.
    pub fn show(&self, ctx: &egui::Context, tab: Option<MapTab>) -> bool {
        let mut open = true;
        let mut tab = tab.filter(|tab| tab.map == self.map);
        egui::Window::new(self.tool.name())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 80.0])
            .show(ctx, |ui| {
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
            });
        open
    }
}
