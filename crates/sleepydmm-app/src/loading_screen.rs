//! The app's icon, and what the window shows while an environment loads.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use eframe::egui::{self, TextureHandle, TextureOptions};

/// The screen stays at least this long, however fast the environment loads, so its quote can be
/// read.
const MIN_TIME: Duration = Duration::from_secs(2);
const ICON_SIDE: f32 = 128.0;
const QUOTES: &str = include_str!("../../../assets/quotes.txt");

/// The icon built in from `assets/icon.png` (see `build.rs`), if there was one: 256 pixels
/// square.
#[cfg(has_icon)]
const ICON: Option<&[u8]> = Some(include_bytes!(concat!(env!("OUT_DIR"), "/icon.rgba")));
#[cfg(not(has_icon))]
const ICON: Option<&[u8]> = None;

/// The window's icon, if the build has one.
pub fn window_icon() -> Option<egui::IconData> {
    ICON.map(|rgba| egui::IconData {
        rgba: rgba.to_vec(),
        width: 256,
        height: 256,
    })
}

/// The loading screen of one load.
pub struct LoadingScreen {
    quote: &'static str,
    /// When it was first drawn, from which it stays its minimum time.
    shown: Option<Instant>,
    icon: Option<TextureHandle>,
}

impl Default for LoadingScreen {
    /// With a quote picked by the clock.
    fn default() -> LoadingScreen {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let seed = now.map_or(0, |since| since.as_micros() as usize);
        let quotes: Vec<&str> = quotes().collect();
        LoadingScreen {
            quote: quotes
                .get(seed % quotes.len().max(1))
                .copied()
                .unwrap_or(""),
            shown: None,
            icon: None,
        }
    }
}

impl LoadingScreen {
    /// True once the screen has been up long enough to make way.
    pub fn done(&self) -> bool {
        self.shown.is_some_and(|shown| shown.elapsed() >= MIN_TIME)
    }

    /// Fills `ui` with the icon, what is loading and the quote.
    pub fn show(&mut self, ui: &mut egui::Ui, name: &str) {
        self.shown.get_or_insert_with(Instant::now);
        if self.icon.is_none()
            && let Some(icon) = window_icon()
        {
            let size = [icon.width as usize, icon.height as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            self.icon = Some(
                ui.ctx()
                    .load_texture("app-icon", image, TextureOptions::LINEAR),
            );
        }
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() / 4.0);
            if let Some(icon) = &self.icon {
                let side = egui::Vec2::splat(ICON_SIDE);
                ui.add(egui::Image::new((icon.id(), side)));
                ui.add_space(12.0);
            }
            ui.heading("SleepyDMM");
            ui.add_space(12.0);
            ui.spinner();
            ui.label(format!("Loading {name}..."));
            ui.add_space(24.0);
            ui.label(egui::RichText::new(self.quote).italics().size(18.0));
        });
    }
}

fn quotes() -> impl Iterator<Item = &'static str> {
    QUOTES
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_are_quotes() {
        assert!(quotes().count() > 0);
    }
}
