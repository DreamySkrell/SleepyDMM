//! Access lists (`req_access`, `req_one_access`) shown as the access datums their ids belong to,
//! one per line, each with Go to Definition and a button that removes it, and a search box that
//! adds one. Used by the variables panel and the tile inspector; the text box beside stays.

use std::path::PathBuf;

use eframe::egui::{self, RichText};
use sleepydmm_core::access::{access_ids, access_value, with_id, without_id};
use sleepydmm_core::env::AccessIds;
use sleepydmm_core::map::Constant;
use sleepydmm_core::var_edit::parse_var_text;

use crate::env_state::EnvState;

/// Most search results listed under the search box.
const MAX_RESULTS: usize = 12;

/// What was done to an access list.
pub enum AccessEdit {
    /// The var's new value.
    Set(Constant),
    /// A file and line to open in VS Code.
    Definition(PathBuf, u32),
}

/// The ids of an access var's value as the variables panel writes it (`list(24,11,67)`), if it
/// is a list of ids.
pub fn ids_of(text: &str) -> Option<Vec<i32>> {
    parse_var_text(text).ok().as_ref().and_then(access_ids)
}

/// The access an id stands for, one line: `…/horizon/paramedic (67)`.
fn id_text(access: &AccessIds, id: i32) -> String {
    match access.get(id) {
        Some(datum) => format!("{} ({id})", access.short_path(&datum.path)),
        None => format!("unknown ({id})"),
    }
}

/// The ids as lines of text, for a tooltip.
pub fn hover_text(access: &AccessIds, ids: &[i32]) -> String {
    if ids.is_empty() {
        return "No access needed".to_owned();
    }
    let lines: Vec<String> = ids
        .iter()
        .map(|&id| {
            let desc = access.get(id).map(|d| d.desc.as_str()).unwrap_or_default();
            match desc {
                "" => id_text(access, id),
                desc => format!("{}: {desc}", id_text(access, id)),
            }
        })
        .collect();
    lines.join("\n")
}

/// The access list editor for the ids `ids`. `search` is the text of its search box, kept by the
/// caller. With `read_only`, it is only shown.
pub fn show(
    ui: &mut egui::Ui,
    env: &EnvState,
    ids: &[i32],
    search: &mut String,
    read_only: bool,
) -> Option<AccessEdit> {
    let access = &env.access;
    let mut edit = None;
    if ids.is_empty() {
        ui.weak("No access needed");
    }
    for &id in ids {
        ui.horizontal(|ui| {
            let datum = access.get(id);
            let text = RichText::new(id_text(access, id)).monospace();
            match datum {
                Some(datum) if datum.desc.is_empty() => {
                    ui.label(text);
                }
                Some(datum) => {
                    ui.label(text).on_hover_text(&datum.desc);
                }
                None => {
                    ui.label(text.color(ui.visuals().warn_fg_color))
                        .on_hover_text("No access datum has this id");
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !read_only
                    && ui
                        .small_button("×")
                        .on_hover_text("Remove this access")
                        .clicked()
                {
                    edit = Some(AccessEdit::Set(access_value(&without_id(ids, id))));
                }
                let definition = datum
                    .and_then(|datum| env.env.find(&datum.path))
                    .and_then(|ty| env.env.definition(ty));
                if let Some((file, line)) = definition
                    && ui
                        .small_button("Go to")
                        .on_hover_text(format!("{}:{line}", file.display()))
                        .clicked()
                {
                    edit = Some(AccessEdit::Definition(file, line));
                }
            });
        });
    }
    if read_only {
        return edit;
    }
    let response = ui.add(
        egui::TextEdit::singleline(search)
            .hint_text("Add access: search")
            .desired_width(f32::INFINITY),
    );
    let needle = search.trim().to_lowercase();
    if needle.is_empty() {
        return edit;
    }
    let found: Vec<_> = access
        .all()
        .iter()
        .filter(|datum| !ids.contains(&datum.id))
        .filter(|datum| {
            datum.path.to_lowercase().contains(&needle)
                || datum.desc.to_lowercase().contains(&needle)
                || datum.id.to_string() == needle
        })
        .take(MAX_RESULTS + 1)
        .collect();
    if found.is_empty() {
        ui.weak("No access found");
    }
    let enter = response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    for (index, datum) in found.iter().take(MAX_RESULTS).enumerate() {
        let text = format!("{} ({})", access.short_path(&datum.path), datum.id);
        let button = ui.add(egui::Button::new(RichText::new(text).monospace()).small());
        let button = if datum.desc.is_empty() {
            button
        } else {
            button.on_hover_text(&datum.desc)
        };
        if button.clicked() || (enter && index == 0) {
            edit = Some(AccessEdit::Set(access_value(&with_id(ids, datum.id))));
            search.clear();
        }
    }
    if found.len() > MAX_RESULTS {
        ui.weak("More found: type more");
    }
    edit
}

#[cfg(test)]
mod tests {
    use eframe::egui::{self, FontId};

    use super::ids_of;

    /// The buttons' symbols are in egui's built-in fonts, so they don't show as boxes.
    #[test]
    fn buttons_have_glyphs() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = FontId::proportional(12.0);
            for c in "🔑×…".chars() {
                assert!(
                    ui.ctx().fonts_mut(|fonts| fonts.has_glyph(&font, c)),
                    "no glyph for {c}"
                );
            }
        });
        output.textures_delta.clear();
    }

    #[test]
    fn ids_of_the_panel_text() {
        assert_eq!(ids_of("list(24,11,67)"), Some(vec![24, 11, 67]));
        assert_eq!(ids_of("null"), Some(vec![]));
        assert_eq!(ids_of("(not constant)"), None);
    }
}
