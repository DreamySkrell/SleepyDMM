//! The environment panel: the atom type tree.
//!
//! It shows `/area`, `/turf`, `/obj` and `/mob`, each type with its icon. Typing in the filter box
//! prunes the tree to the types whose path contains the text, and their ancestors, all expanded
//! (but collapsible); the matching types are drawn bright. In visibility mode each type has a
//! checkbox that hides it (and its subtypes) on the map; a partly checked box means some subtype
//! is hidden. Right click on a type: find it (or its subtypes too) on the map, replace it as a
//! base type, copy its path, or open its definition in VS Code. Abstract types are greyed out:
//! they can be selected, but not placed.
//!
//! The tree is flattened into rows and drawn with `show_rows`, so only rows on screen are laid out.

use std::collections::HashSet;
use std::hash::Hash;
use std::path::PathBuf;

use eframe::egui::{self, TextEdit};
use sleepydmm_core::env::TypeId;
use sleepydmm_core::search::TypeMatch;
use sleepydmm_core::view::Visibility;

use crate::env_state::EnvState;

const ROOTS: [&str; 4] = ["/area", "/turf", "/obj", "/mob"];
/// Icon size and indent per depth at text scale 1.
const ICON: f32 = 16.0;
const INDENT: f32 = 14.0;
/// Width of the expand arrow's slot at text scale 1, kept empty for types without subtypes.
const ARROW: f32 = 12.0;
/// Opacity of the icons of abstract types, and of types that don't match the filter.
const DIM_OPACITY: f32 = 0.4;
/// Why an abstract type is greyed out.
pub const ABSTRACT_HINT: &str = "Abstract type: it can't be placed";

/// What a type's right-click menu asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeAction {
    /// Search the map for this type, or its subtypes too.
    Find(String, TypeMatch),
    /// Open Replace Base Type on this type.
    ReplaceBase(String),
    /// Open this file at this line in VS Code.
    OpenDefinition(PathBuf, u32),
}

#[derive(Default)]
pub struct EnvTree {
    /// Chosen in a right-click menu this frame.
    action: Option<TreeAction>,
    filter: String,
    /// Checkbox mode: toggle visibility instead of showing icons.
    pub visibility_mode: bool,
    /// While filtering, grey out the types shown only because a subtype matches.
    pub dim_unmatched: bool,
    expanded: HashSet<TypeId>,
    /// Rows of the tree as expanded now. `None` when it must be rebuilt.
    rows: Option<Vec<Row<TypeId>>>,
    /// The pruned tree for the filter text, when there is one.
    filtered: Option<Filtered>,
    /// A type to scroll to on the next frame.
    scroll_to: Option<TypeId>,
}

/// The tree pruned to a filter's matches.
struct Filtered {
    /// The filter text this is for.
    text: String,
    matches: HashSet<TypeId>,
    /// The matches and their ancestors.
    shown: HashSet<TypeId>,
    /// Types collapsed by hand; the pruned tree starts fully expanded.
    collapsed: HashSet<TypeId>,
    /// `None` when it must be rebuilt.
    rows: Option<Vec<Row<TypeId>>>,
}

/// How a row is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Look {
    /// Not filtering.
    Normal,
    /// Matches the filter.
    Match,
    /// Shown only for a subtype that matches.
    Dim,
}

/// A row of the flattened tree.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Row<T> {
    id: T,
    depth: usize,
    /// `None` if the type has no subtypes to show, else whether they are shown.
    open: Option<bool>,
}

impl EnvTree {
    /// Expands the tree down to `path` and scrolls to it (after Pick selects a type).
    pub fn reveal(&mut self, env: &EnvState, path: &str) {
        let Some(id) = env.env.find(path) else { return };
        let mut parent = env.env.parent(id);
        while let Some(ancestor) = parent {
            self.expanded.insert(ancestor);
            parent = env.env.parent(ancestor);
        }
        self.rows = None;
        self.filter.clear();
        self.scroll_to = Some(id);
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &mut Visibility,
        selected: &mut Option<String>,
        scale: f32,
    ) -> Option<TreeAction> {
        self.show_tree(ui, env, visibility, selected, scale);
        self.action.take()
    }

    fn show_tree(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &mut Visibility,
        selected: &mut Option<String>,
        scale: f32,
    ) {
        // F over the tree toggles visibility mode: F, hide a type or two, F again. Not while
        // typing (in the filter box or anywhere else).
        let pointer_over = ui.rect_contains_pointer(ui.max_rect());
        if pointer_over
            && !ui.ctx().egui_wants_keyboard_input()
            && ui.input(|i| i.key_pressed(egui::Key::F) && i.modifiers.is_none())
        {
            self.visibility_mode = !self.visibility_mode;
        }
        // Buttons first, right to left, so the filter box takes exactly the width that is left.
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("⊟").on_hover_text("Collapse all").clicked() {
                    if self.filter.trim().is_empty() {
                        self.expanded.clear();
                        self.rows = None;
                    } else if let Some(filtered) = &mut self.filtered {
                        filtered.collapsed = filtered.shown.clone();
                        filtered.rows = None;
                    }
                }
                ui.toggle_value(&mut self.visibility_mode, "👁")
                    .on_hover_text("Visibility: check types to show on the map (F)");
                filter_box(ui, &mut self.filter, "Filter types");
            });
        });
        ui.separator();

        let filter = self.filter.trim().to_owned();
        let row_height = ui.spacing().interact_size.y.max(ICON * scale + 2.0);
        let roots: Vec<TypeId> = ROOTS.iter().filter_map(|root| env.env.find(root)).collect();
        let children = |id| env.env.children(id);
        let (rows, matches) = if filter.is_empty() {
            let rows = self.rows.get_or_insert_with(|| {
                flatten(&roots, &children, &|id| self.expanded.contains(&id), None)
            });
            (rows.clone(), None)
        } else {
            if self
                .filtered
                .as_ref()
                .is_none_or(|filtered| filtered.text != filter)
            {
                let mut filtered = Filtered {
                    text: filter.clone(),
                    matches: HashSet::new(),
                    shown: HashSet::new(),
                    collapsed: HashSet::new(),
                    rows: None,
                };
                let is_match = |id| env.env.path(id).contains(filter.as_str());
                prune(&roots, &children, &is_match, &mut filtered.shown);
                filtered.matches = filtered
                    .shown
                    .iter()
                    .copied()
                    .filter(|&id| is_match(id))
                    .collect();
                self.filtered = Some(filtered);
            }
            let filtered = self.filtered.as_mut().expect("just set");
            let rows = filtered.rows.get_or_insert_with(|| {
                flatten(
                    &roots,
                    &children,
                    &|id| !filtered.collapsed.contains(&id),
                    Some(&filtered.shown),
                )
            });
            let rows = rows.clone();
            ui.weak(format!("{} types", filtered.matches.len()));
            (rows, Some(filtered.matches.clone()))
        };

        let mut scroll = egui::ScrollArea::both().auto_shrink(false);
        if let Some(target) = self.scroll_to.take()
            && let Some(index) = rows.iter().position(|row| row.id == target)
        {
            let spaced = row_height + ui.spacing().item_spacing.y;
            let offset = index as f32 * spaced - ui.available_height() / 2.0;
            scroll = scroll.vertical_scroll_offset(offset.max(0.0));
        }
        let mut toggled = None;
        scroll.show_rows(ui, row_height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let look = match &matches {
                    None => Look::Normal,
                    Some(m) if m.contains(&row.id) => Look::Match,
                    Some(_) if self.dim_unmatched => Look::Dim,
                    Some(_) => Look::Normal,
                };
                if self.row(ui, env, visibility, selected, scale, *row, look) {
                    toggled = Some(row.id);
                }
            }
        });
        if let Some(id) = toggled {
            match &mut self.filtered {
                Some(filtered) if matches.is_some() => {
                    if !filtered.collapsed.remove(&id) {
                        filtered.collapsed.insert(id);
                    }
                    filtered.rows = None;
                }
                _ => self.toggle(id),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn row(
        &mut self,
        ui: &mut egui::Ui,
        env: &mut EnvState,
        visibility: &mut Visibility,
        selected: &mut Option<String>,
        scale: f32,
        row: Row<TypeId>,
        look: Look,
    ) -> bool {
        let Row { id, depth, open } = row;
        let mut toggle = false;
        let path = env.env.path(id).to_owned();
        let icon = ICON * scale;
        let is_abstract = env.env.is_abstract(&path);
        let dim = is_abstract || look == Look::Dim;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0 * scale;
            ui.add_space(depth as f32 * INDENT * scale);
            if self.visibility_mode {
                let visible = visibility.is_visible(&path);
                let partly = visible && visibility.has_hidden_subtype(&path);
                let mut checked = visible && !partly;
                let checkbox = egui::Checkbox::without_text(&mut checked).indeterminate(partly);
                if ui.add(checkbox).changed() {
                    visibility.toggle(&path);
                }
            } else {
                match env.type_icon(ui.ctx(), &path, icon) {
                    Some(image) => {
                        ui.scope(|ui| {
                            if dim {
                                ui.multiply_opacity(DIM_OPACITY);
                            }
                            ui.add(image);
                        });
                    }
                    None => ui.add_space(icon),
                }
            }
            let has_children = !env.env.children(id).is_empty();
            let arrow_size = egui::vec2(ARROW * scale, ui.spacing().interact_size.y);
            if let Some(open) = open {
                let arrow = if open { "⏷" } else { "⏵" };
                let button = egui::Button::new(arrow).frame(false).small();
                if ui.add_sized(arrow_size, button).clicked() {
                    toggle = true;
                }
            } else {
                ui.add_space(arrow_size.x);
            }
            let is_selected = selected.as_deref() == Some(path.as_str());
            let mut text = egui::RichText::new(env.env.name(id));
            if look == Look::Match {
                text = text.strong();
            }
            if dim {
                text = text.weak();
            }
            let mut label = ui.selectable_label(is_selected, text);
            if is_abstract {
                label = label.on_hover_text(ABSTRACT_HINT);
            } else if look == Look::Dim {
                label = label.on_hover_text("Shown for a subtype that matches the filter");
            }
            if label.clicked() {
                *selected = Some(path.clone());
            }
            if label.double_clicked() && open.is_some() {
                toggle = true;
            }
            label.context_menu(|ui| {
                ui.label(egui::RichText::new(&path).monospace().weak());
                ui.separator();
                if ui
                    .button("Find on Map")
                    .on_hover_text("Search the current map for this type")
                    .clicked()
                {
                    self.action = Some(TreeAction::Find(path.clone(), TypeMatch::Exact));
                }
                if ui
                    .add_enabled(has_children, egui::Button::new("Find with Subtypes"))
                    .on_hover_text("Search the current map for this type and its subtypes")
                    .clicked()
                {
                    self.action = Some(TreeAction::Find(path.clone(), TypeMatch::WithSubtypes));
                }
                if ui
                    .button("Replace Base Type...")
                    .on_hover_text(
                        "Move the map's atoms of this type and its subtypes to another type's \
                         subpaths",
                    )
                    .clicked()
                {
                    self.action = Some(TreeAction::ReplaceBase(path.clone()));
                }
                if ui.button("Copy Type").clicked() {
                    ui.ctx().copy_text(path.clone());
                }
                if let Some((file, line)) = definition_button(ui, env, &path) {
                    self.action = Some(TreeAction::OpenDefinition(file, line));
                }
            });
        });
        toggle
    }

    fn toggle(&mut self, id: TypeId) {
        if !self.expanded.remove(&id) {
            self.expanded.insert(id);
        }
        self.rows = None;
    }
}

/// A single-line filter box with a button at its right end that clears it.
pub fn filter_box(ui: &mut egui::Ui, text: &mut String, hint: &str) -> egui::Response {
    let size = ui.text_style_height(&egui::TextStyle::Body);
    let margin = egui::Margin {
        left: 4,
        right: 6 + size as i8,
        top: 2,
        bottom: 2,
    };
    let response = ui.add(
        TextEdit::singleline(text)
            .hint_text(hint)
            .margin(margin)
            .desired_width(ui.available_width()),
    );
    if !text.is_empty() {
        let rect = egui::Rect::from_center_size(
            egui::pos2(
                response.rect.right() - 4.0 - size / 2.0,
                response.rect.center().y,
            ),
            egui::Vec2::splat(size),
        );
        let clear = ui
            .interact(rect, response.id.with("clear"), egui::Sense::click())
            .on_hover_text("Clear");
        let color = ui.style().interact(&clear).fg_stroke.color;
        let cross = rect.shrink(size * 0.25);
        let stroke = egui::Stroke::new(1.5, color);
        let painter = ui.painter();
        painter.line_segment([cross.left_top(), cross.right_bottom()], stroke);
        painter.line_segment([cross.right_top(), cross.left_bottom()], stroke);
        if clear.clicked() {
            text.clear();
        }
    }
    response
}

/// A menu's Go to Definition on a type; returns the file and line to open once clicked.
pub fn definition_button(ui: &mut egui::Ui, env: &EnvState, path: &str) -> Option<(PathBuf, u32)> {
    let id = env.env.find(path);
    let definition = id.and_then(|id| env.env.definition(id));
    let why_not = match id {
        Some(_) => "Built into BYOND, not defined in the code",
        None => "The loaded code has no such type",
    };
    let button = ui
        .add_enabled(definition.is_some(), egui::Button::new("Go to Definition"))
        .on_disabled_hover_text(why_not);
    let (file, line) = definition?;
    let button = button.on_hover_text(format!("{}:{line}", file.display()));
    button.clicked().then_some((file, line))
}

/// Flattens the tree under `roots` into rows, descending into a type when `open` says so. With
/// `shown`, only those types are included.
fn flatten<'a, T: Copy + Eq + Hash + 'a>(
    roots: &[T],
    children: &impl Fn(T) -> &'a [T],
    open: &impl Fn(T) -> bool,
    shown: Option<&HashSet<T>>,
) -> Vec<Row<T>> {
    fn walk<'a, T: Copy + Eq + Hash + 'a>(
        id: T,
        depth: usize,
        children: &impl Fn(T) -> &'a [T],
        open: &impl Fn(T) -> bool,
        shown: Option<&HashSet<T>>,
        rows: &mut Vec<Row<T>>,
    ) {
        let is_shown = |id: &&T| shown.is_none_or(|shown| shown.contains(*id));
        let has_children = children(id).iter().any(|c| is_shown(&c));
        let is_open = has_children && open(id);
        rows.push(Row {
            id,
            depth,
            open: has_children.then_some(is_open),
        });
        if is_open {
            for child in children(id).iter().filter(is_shown) {
                walk(*child, depth + 1, children, open, shown, rows);
            }
        }
    }
    let mut rows = Vec::new();
    for &root in roots {
        if shown.is_none_or(|shown| shown.contains(&root)) {
            walk(root, 0, children, open, shown, &mut rows);
        }
    }
    rows
}

/// Adds to `shown` every type under `roots` that matches, and its ancestors.
fn prune<'a, T: Copy + Eq + Hash + 'a>(
    roots: &[T],
    children: &impl Fn(T) -> &'a [T],
    is_match: &impl Fn(T) -> bool,
    shown: &mut HashSet<T>,
) {
    fn walk<'a, T: Copy + Eq + Hash + 'a>(
        id: T,
        children: &impl Fn(T) -> &'a [T],
        is_match: &impl Fn(T) -> bool,
        shown: &mut HashSet<T>,
    ) -> bool {
        let mut any = is_match(id);
        for &child in children(id) {
            any |= walk(child, children, is_match, shown);
        }
        if any {
            shown.insert(id);
        }
        any
    }
    for &root in roots {
        walk(root, children, is_match, shown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0 has children 1 and 2; 1 has 3 and 4; 2 has 5.
    const TREE: [&[u32]; 6] = [&[1, 2], &[3, 4], &[5], &[], &[], &[]];

    fn children(id: u32) -> &'static [u32] {
        TREE[id as usize]
    }

    #[test]
    fn prune_keeps_matches_and_ancestors() {
        let mut shown = HashSet::new();
        prune(&[0], &children, &|id| id == 4, &mut shown);
        assert_eq!(shown, HashSet::from([0, 1, 4]));
    }

    #[test]
    fn prune_without_matches_is_empty() {
        let mut shown = HashSet::new();
        prune(&[0], &children, &|_| false, &mut shown);
        assert!(shown.is_empty());
    }

    #[test]
    fn flatten_pruned_tree() {
        let shown = HashSet::from([0, 1, 4, 2, 5]);
        let rows = flatten(&[0], &children, &|_| true, Some(&shown));
        let ids: Vec<_> = rows.iter().map(|r| (r.id, r.depth, r.open)).collect();
        assert_eq!(
            ids,
            [
                (0, 0, Some(true)),
                (1, 1, Some(true)),
                (4, 2, None),
                (2, 1, Some(true)),
                (5, 2, None),
            ]
        );
    }

    #[test]
    fn flatten_collapsed() {
        let shown = HashSet::from([0, 1, 4]);
        let rows = flatten(&[0], &children, &|id| id != 1, Some(&shown));
        let ids: Vec<_> = rows.iter().map(|r| (r.id, r.open)).collect();
        assert_eq!(ids, [(0, Some(true)), (1, Some(false))]);
    }

    #[test]
    fn flatten_unfiltered() {
        let rows = flatten(&[0], &children, &|id| id == 0, None);
        let ids: Vec<_> = rows.iter().map(|r| (r.id, r.open)).collect();
        assert_eq!(ids, [(0, Some(true)), (1, Some(false)), (2, Some(false))]);
    }
}
