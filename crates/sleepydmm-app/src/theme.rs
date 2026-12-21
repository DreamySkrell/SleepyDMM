//! The app's accent colour: the icon's purple where egui would use blue (selected buttons and
//! text, links, focus outlines).

use egui::{Color32, Stroke, Theme};

pub fn apply(ctx: &egui::Context) {
    ctx.style_mut_of(Theme::Dark, |style| {
        let visuals = &mut style.visuals;
        visuals.selection.bg_fill = Color32::from_rgb(98, 58, 165);
        visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(232, 218, 255));
        visuals.hyperlink_color = Color32::from_rgb(190, 160, 255);
    });
    ctx.style_mut_of(Theme::Light, |style| {
        let visuals = &mut style.visuals;
        visuals.selection.bg_fill = Color32::from_rgb(208, 188, 245);
        visuals.selection.stroke = Stroke::new(1.0, Color32::from_rgb(58, 30, 110));
        visuals.hyperlink_color = Color32::from_rgb(110, 60, 190);
    });
}
