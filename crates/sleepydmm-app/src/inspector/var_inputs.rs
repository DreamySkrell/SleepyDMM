//! The inputs beside the text box of some vars (`sleepydmm_core::var_input`): arrows and a list
//! for `dir`, a colour swatch for `color`, a handle to drag for `pixel_x` and `pixel_y`, and for
//! text vars (`name`, `desc`) a toggle between typing text and typing the value as written.
//!
//! Dragging and picking change the map as they go, and end as one undo step when the mouse is let
//! go of or the picker closes.

use eframe::egui::{self, Color32, Id, Pos2, Rect, TextStyle, color_picker, pos2, vec2};
use sleepydmm_core::Document;
use sleepydmm_core::inspect::VarRow;
use sleepydmm_core::map::{Constant, Prefab};
use sleepydmm_core::var_input::{
    LiveEdit, VarInput, color_value, dir_label, dirs, dragged_pixels, step_dir,
};
use sleepydmm_core::workspace::{DocId, Workspace};

use super::{Inspector, Mode};
use crate::env_state::EnvState;
use crate::map_tab::{MapTab, MapView};

/// How wide the colour picker's sliders are.
const PICKER_WIDTH: f32 = 200.0;

/// What was done with the inputs this frame.
#[derive(Default)]
pub struct InputEvents {
    /// A dir chosen for a var.
    pub dir: Option<(String, i32)>,
    /// A drag begun: the var, where the mouse went down and the value then.
    drag: Option<(String, f32, f32)>,
    /// A colour changed in the picker: the var, its value so far and the colour.
    color: Option<(String, String, [u8; 3])>,
    /// The var whose picker is open.
    picker: Option<String>,
    /// A text var switched between typing text and typing the value as written.
    pub raw_toggle: Option<String>,
}

/// What holds a live edit open.
enum Grip {
    /// The mouse button, since it went down at `origin` with the value at `start`.
    Drag { origin: f32, start: f32 },
    /// The colour picker.
    Picker,
}

/// A live edit in progress.
pub struct Live {
    edit: LiveEdit,
    /// The map it changes; none for a prefab-mode edit that only makes a new prefab.
    map: Option<DocId>,
    instance: bool,
    /// The prefab was a new one being made ("New").
    staged: bool,
    grip: Grip,
}

/// A small square button at `rect` with an id of its own, so that it keeps its state when the
/// widgets above it come and go. Without a `sense` it is shown as disabled.
fn square(
    ui: &egui::Ui,
    rect: Rect,
    id: Id,
    text: &str,
    sense: Option<egui::Sense>,
) -> egui::Response {
    let response = ui.interact(rect, id, sense.unwrap_or(egui::Sense::hover()));
    let visuals = match sense {
        Some(_) => ui.style().interact(&response),
        None => &ui.visuals().widgets.noninteractive,
    };
    let color = match sense {
        Some(_) => visuals.text_color(),
        None => ui.visuals().weak_text_color(),
    };
    ui.painter().rect_filled(
        rect.shrink(1.0),
        visuals.corner_radius,
        visuals.weak_bg_fill,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        text,
        TextStyle::Monospace.resolve(ui.style()),
        color,
    );
    response
}

/// Shows the input of `row`, ending at `right_top`. Returns how wide it is. `raw`: a text var is
/// typed as written.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut egui::Ui,
    right_top: Pos2,
    size: f32,
    row: &VarRow,
    input: &VarInput,
    dir_count: u32,
    raw: bool,
    events: &mut InputEvents,
) -> f32 {
    let name = &row.name;
    let slot = |from_right: f32| {
        Rect::from_min_size(
            pos2(right_top.x - from_right * size, right_top.y),
            vec2(size, size),
        )
    };
    match *input {
        VarInput::Dir(current) => {
            let can_step = dirs(dir_count).len() > 1;
            for (from_right, forward, text, hover) in [
                (3.0, false, "⏴", "Previous dir (anticlockwise)"),
                (1.0, true, "⏵", "Next dir (clockwise)"),
            ] {
                let id = ui.make_persistent_id(("var-dir-step", forward));
                let sense = can_step.then(egui::Sense::click);
                let response = square(ui, slot(from_right), id, text, sense);
                if response.on_hover_text(hover).clicked() {
                    events.dir = Some((name.clone(), step_dir(current, dir_count, forward)));
                }
            }
            let label = current.map(dir_label);
            let arrow = label
                .as_deref()
                .and_then(|label| label.split_once(' '))
                .map_or("?", |(arrow, _)| arrow);
            let id = ui.make_persistent_id("var-dir-list");
            let button = square(ui, slot(2.0), id, arrow, Some(egui::Sense::click()))
                .on_hover_text(label.as_deref().unwrap_or("Choose a dir"));
            egui::Popup::menu(&button).id(id.with("popup")).show(|ui| {
                for &dir in dirs(dir_count) {
                    let text = egui::RichText::new(dir_label(dir)).monospace();
                    if ui.selectable_label(current == Some(dir), text).clicked() {
                        events.dir = Some((name.clone(), dir));
                    }
                }
            });
            3.0 * size
        }
        VarInput::Color(rgb) => {
            let id = ui.make_persistent_id("var-color");
            let rect = slot(1.0);
            let button = ui
                .interact(rect, id, egui::Sense::click())
                .on_hover_text("Pick a colour");
            let swatch = rect.shrink(2.0);
            let visuals = ui.style().interact(&button);
            if let Some([r, g, b]) = rgb {
                ui.painter()
                    .rect_filled(swatch, 2.0, Color32::from_rgb(r, g, b));
            } else {
                // No colour: struck through.
                ui.painter().line_segment(
                    [swatch.left_bottom(), swatch.right_top()],
                    visuals.fg_stroke,
                );
            }
            ui.painter()
                .rect_stroke(swatch, 2.0, visuals.fg_stroke, egui::StrokeKind::Outside);
            let popup = egui::Popup::from_toggle_button_response(&button)
                .id(id.with("popup"))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.spacing_mut().slider_width = PICKER_WIDTH;
                    let [r, g, b] = rgb.unwrap_or([255; 3]);
                    let mut color = Color32::from_rgb(r, g, b);
                    if color_picker::color_picker_color32(
                        ui,
                        &mut color,
                        color_picker::Alpha::Opaque,
                    ) {
                        let rgb = [color.r(), color.g(), color.b()];
                        events.color = Some((name.clone(), row.value.clone(), rgb));
                    }
                });
            if popup.is_some() {
                events.picker = Some(name.clone());
            }
            size
        }
        VarInput::Pixels(value) => {
            let id = ui.make_persistent_id(("var-drag", name));
            let response = square(ui, slot(1.0), id, "↔", Some(egui::Sense::drag()))
                .on_hover_cursor(egui::CursorIcon::ResizeHorizontal)
                .on_hover_text("Drag to change");
            if response.drag_started()
                && let Some(origin) = ui.input(|i| i.pointer.press_origin())
            {
                events.drag = Some((name.clone(), origin.x, value));
            }
            size
        }
        VarInput::Text(true) => {
            let hover = if raw {
                "Typed as written, in quotes with escapes. Click to type it as text"
            } else {
                "Typed as text, without quotes. Click to type it as written, in quotes"
            };
            let id = ui.make_persistent_id(("var-raw-text", name));
            let rect = slot(1.0);
            let response = square(ui, rect, id, "\"\"", Some(egui::Sense::click()));
            if raw {
                let stroke = ui.visuals().selection.stroke;
                ui.painter().rect_stroke(
                    rect.shrink(1.0),
                    ui.visuals().widgets.inactive.corner_radius,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
            if response.on_hover_text(hover).clicked() {
                events.raw_toggle = Some(name.clone());
            }
            size
        }
        VarInput::Text(false) => {
            let id = ui.make_persistent_id(("var-not-text", name));
            square(ui, slot(1.0), id, "⚠", None).on_hover_text(format!(
                "{name} should be text, but this isn't: it is typed as written. Type it in                  quotes, or reset it"
            ));
            size
        }
    }
}

/// The document of an open map.
fn doc_mut(workspace: &mut Workspace<MapView>, map: Option<DocId>) -> Option<&mut Document> {
    let map = map?;
    let view = workspace.views().find(|view| view.doc == map)?.id;
    workspace.tab_mut(view).map(|tab| tab.doc)
}

impl Inspector {
    /// Starts, carries on and ends live edits, as this frame's input says. `prefab` is the one
    /// shown. Returns an error to report, if an edit failed.
    pub(super) fn run_live(
        &mut self,
        ui: &egui::Ui,
        env: &EnvState,
        workspace: &mut Workspace<MapView>,
        prefab: &Prefab,
        events: &mut InputEvents,
    ) -> Option<String> {
        let mut error = None;
        if let Some((name, origin, start)) = events.drag.take() {
            self.end_live(workspace);
            self.begin_live(workspace, prefab, &name, Grip::Drag { origin, start });
        }
        if let Some((name, old, rgb)) = events.color.take() {
            let going = self.live.as_ref().is_some_and(|live| {
                matches!(live.grip, Grip::Picker)
                    && live.edit.var() == name
                    && live.edit.prefab() == prefab
            });
            if !going {
                self.end_live(workspace);
                self.begin_live(workspace, prefab, &name, Grip::Picker);
            }
            error = self.set_live(env, workspace, color_value(&old, rgb));
        }
        let Some(live) = &self.live else {
            return error;
        };
        match live.grip {
            Grip::Drag { origin, start } => {
                let (down, pointer) =
                    ui.input(|i| (i.pointer.primary_down(), i.pointer.latest_pos()));
                if let Some(pointer) = pointer {
                    let value = dragged_pixels(start, pointer.x - origin);
                    error = error.or(self.set_live(env, workspace, value));
                }
                if !down {
                    self.end_live(workspace);
                }
            }
            Grip::Picker => {
                if events.picker.as_deref() != Some(live.edit.var()) {
                    self.end_live(workspace);
                }
            }
        }
        error
    }

    fn begin_live(
        &mut self,
        workspace: &mut Workspace<MapView>,
        prefab: &Prefab,
        var: &str,
        grip: Grip,
    ) {
        let mut tab = workspace.focused_mut().map(MapTab::from);
        if let Some(tab) = &mut tab {
            tab.view.tools.end_stroke(tab.doc);
        }
        let mut staged = false;
        let (edit, map, instance) = match (self.mode, &self.instance, &tab) {
            (Mode::Instance, Some((id, atom)), Some(tab)) if tab.map == *id => {
                (LiveEdit::instance(atom, var), Some(*id), true)
            }
            (Mode::Instance, ..) => return,
            (Mode::Prefab, ..) => {
                // A new prefab: the map's copies of the one it came from stay.
                staged = self.staged.take().is_some();
                let tab = tab.as_ref().filter(|_| !staged);
                let map = tab.map(|tab| tab.doc.map());
                (
                    LiveEdit::copies(map, prefab, var),
                    tab.map(|tab| tab.map),
                    false,
                )
            }
        };
        self.error = None;
        self.live = Some(Live {
            edit,
            map,
            instance,
            staged,
            grip,
        });
    }

    /// Gives the var being edited live a new value, and follows the prefab it makes.
    fn set_live(
        &mut self,
        env: &EnvState,
        workspace: &mut Workspace<MapView>,
        value: Constant,
    ) -> Option<String> {
        let live = self.live.as_mut()?;
        let name = if live.instance {
            "Edit Variable"
        } else {
            "Replace Prefab"
        };
        let before = live.edit.prefab().clone();
        let doc = doc_mut(workspace, live.map);
        match live.edit.set(&env.env, doc, name, value) {
            Ok(true) => {
                let new = live.edit.prefab().clone();
                if new != before {
                    if live.instance
                        && let Some((_, atom)) = &mut self.instance
                    {
                        atom.prefab = new.clone();
                    }
                    self.selected_prefab = Some(new);
                }
                None
            }
            // Something else changed the map: the edit is over.
            Ok(false) => {
                self.end_live(workspace);
                None
            }
            Err(error) => {
                self.end_live(workspace);
                Some(format!("Edit failed: {error}"))
            }
        }
    }

    /// Ends the live edit, if there is one.
    pub(super) fn end_live(&mut self, workspace: &mut Workspace<MapView>) {
        let Some(live) = self.live.take() else {
            return;
        };
        let prefab = live.edit.prefab().clone();
        let changed = live.edit.is_changed();
        let doc = doc_mut(workspace, live.map);
        live.edit.finish(doc);
        if !live.instance {
            if changed {
                self.add_extras([prefab]);
            } else if live.staged {
                self.staged = Some(prefab);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use eframe::egui::{self, FontId};
    use sleepydmm_core::var_input::{dir_label, dirs};

    /// The arrows are in egui's built-in fonts, so they don't show as boxes.
    #[test]
    fn arrows_have_glyphs() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut text: String = dirs(8).iter().map(|&dir| dir_label(dir)).collect();
            text.push_str("⏴⏵↔");
            let font = FontId::monospace(12.0);
            for c in text.chars() {
                assert!(
                    ui.ctx().fonts_mut(|fonts| fonts.has_glyph(&font, c)),
                    "no glyph for {c}"
                );
            }
        });
        // Nothing draws them.
        output.textures_delta.clear();
    }
}
