//! The app's look: always dark, with the icon's purple where egui would use blue (selected buttons
//! and text, links, focus outlines).
//!
//! egui follows the system theme by default, which on Windows set to light mode gives a white UI
//! around a map view drawn for a dark one, so the theme is fixed to dark.

use egui::{Color32, Stroke, Theme, ThemePreference};

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(ThemePreference::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        let visuals = &mut style.visuals;
        visuals.selection.bg_fill = Color32::from_rgb(98, 58, 165);
        visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(232, 218, 255));
        visuals.hyperlink_color = Color32::from_rgb(190, 160, 255);
    });
}
