//! Per-panel text size: Ctrl+wheel over a side panel makes its text (and icons) bigger or smaller.

use eframe::egui;

/// Wheel distance in points that counts as one notch, for trackpads and smooth wheels.
pub const POINTS_PER_NOTCH: f32 = 50.0;
/// Text scale change per wheel notch.
const STEP: f32 = 0.1;
const MIN_SCALE: f32 = 0.5;
const MAX_SCALE: f32 = 4.0;

/// The wheel movement this frame, in points (positive is up/away), whatever unit the device
/// reports.
pub fn wheel_points(ui: &egui::Ui) -> f32 {
    ui.input(|i| {
        i.events
            .iter()
            .map(|event| match event {
                egui::Event::MouseWheel { unit, delta, .. } => match unit {
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                        delta.y * POINTS_PER_NOTCH
                    }
                    egui::MouseWheelUnit::Point => delta.y,
                },
                _ => 0.0,
            })
            .sum()
    })
}

/// One panel's text scale.
pub struct PanelText {
    default: f32,
    /// 1.0 is egui's normal size.
    pub scale: f32,
    /// Wheel movement not yet a whole notch.
    wheel: f32,
}

impl PanelText {
    pub fn new(default: f32) -> PanelText {
        PanelText {
            default,
            scale: default,
            wheel: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.scale = self.default;
        self.wheel = 0.0;
    }

    /// Applies Ctrl+wheel if the pointer is over `rect`, then scales `ui`'s text and the widget
    /// sizes that go with it.
    pub fn apply(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        if ui.rect_contains_pointer(rect) && ui.input(|i| i.modifiers.command) {
            self.wheel += wheel_points(ui);
            let steps = (self.wheel / POINTS_PER_NOTCH).trunc();
            if steps != 0.0 {
                self.wheel -= steps * POINTS_PER_NOTCH;
                // Round to whole steps so the scale stays 100%, 110%... rather than drifting.
                let scale = ((self.scale + steps * STEP) / STEP).round() * STEP;
                self.scale = scale.clamp(MIN_SCALE, MAX_SCALE);
            }
        } else {
            self.wheel = 0.0;
        }
        scale_style(ui.style_mut(), self.scale);
    }
}

fn scale_style(style: &mut egui::Style, scale: f32) {
    for font in style.text_styles.values_mut() {
        font.size *= scale;
    }
    let spacing = &mut style.spacing;
    spacing.interact_size *= scale;
    spacing.icon_width *= scale;
    spacing.icon_width_inner *= scale;
    spacing.icon_spacing *= scale;
}
