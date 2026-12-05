//! Map comments written over the map (`sleepydmm_core::doc_comments`): the name, a bit bigger,
//! above the desc, on a dark box. They scale with the map.
//!
//! Text is laid out at the size it has on screen, so it is sharp, and the shape is then scaled to
//! the map layer's world pixels.

use eframe::egui::{
    self, Color32, FontId, Pos2, Rect, Shape, TextFormat, Vec2, emath::TSTransform,
    epaint::TextShape, text::LayoutJob,
};
use sleepydmm_core::doc_comments::{DocComment, doc_comments};
use sleepydmm_core::view::{AtomFilter, Visibility};

use super::{GOLD, MapTab};
use crate::env_state::EnvState;

/// The name's height, as a multiple of the desc's.
const TITLE_SCALE: f32 = 1.25;
const BOX: Color32 = Color32::from_black_alpha(225);
/// The box's margin around the text, as a share of the desc's height.
const MARGIN: f32 = 0.25;
/// Text smaller than this on screen, in points, is left out: it couldn't be read.
const SMALLEST: f32 = 3.0;
/// The biggest text is laid out at, in points; beyond it the shape is stretched.
const LARGEST: f32 = 96.0;

/// A view's comments, with what they were found with.
pub(super) struct Comments {
    key: Key,
    found: Vec<DocComment>,
}

#[derive(PartialEq)]
struct Key {
    revision: u64,
    z: i32,
    visibility: u64,
    atom_filter: AtomFilter,
}

impl MapTab<'_> {
    /// Finds the comments of the z-level on show again, if anything about them may have changed.
    pub(super) fn update_comments(&mut self, env: &EnvState, visibility: &Visibility) {
        let Some(config) = env.config.as_ref().and_then(|c| c.doc_comments.as_ref()) else {
            self.view.comments = None;
            return;
        };
        let revision = self.doc.revision();
        let (z, filter) = (self.view.z, self.view.chunks.atom_filter());
        let current = self.view.comments.as_ref().is_some_and(|comments| {
            let key = &comments.key;
            (key.revision, key.z, key.visibility) == (revision, z, visibility.generation())
                && key.atom_filter == *filter
        });
        if current {
            return;
        }
        let found = doc_comments(self.doc.map(), z, &env.env, config, visibility, filter);
        let key = Key {
            revision,
            z,
            visibility: visibility.generation(),
            atom_filter: filter.clone(),
        };
        self.view.comments = Some(Comments { key, found });
    }

    /// Writes the comments on the map layer, whose pixels `painter` takes.
    pub(super) fn paint_comments(&self, painter: &egui::Painter) {
        let Some(comments) = &self.view.comments else {
            return;
        };
        let zoom = self.view.camera.zoom();
        for comment in &comments.found {
            if comment.size * zoom < SMALLEST {
                continue;
            }
            // The desc's height in points, and world pixels per point.
            let points = (comment.size * zoom).round().clamp(1.0, LARGEST);
            let scale = comment.size / points;
            let mut job = LayoutJob::default();
            let mut add = |text: &str, size: f32, color| {
                let format = TextFormat {
                    font_id: FontId::proportional(size),
                    color,
                    ..TextFormat::default()
                };
                job.append(text, 0.0, format);
            };
            if !comment.title.is_empty() {
                add(&comment.title, points * TITLE_SCALE, GOLD);
                if !comment.text.is_empty() {
                    add("\n", points * TITLE_SCALE, GOLD);
                }
            }
            add(&comment.text, points, Color32::WHITE);
            if job.is_empty() {
                continue;
            }
            let galley = painter.layout_job(job);
            let anchor = Pos2::new(comment.anchor.x, comment.anchor.y);
            let margin = Vec2::splat(comment.size * MARGIN);
            let area = Rect::from_min_size(anchor, galley.size() * scale + 2.0 * margin);
            if !painter.clip_rect().intersects(area) {
                continue;
            }
            painter.rect_filled(area, margin.x, BOX);
            let mut text = Shape::Text(TextShape::new(Pos2::ZERO, galley, Color32::WHITE));
            text.transform(TSTransform::new((anchor + margin).to_vec2(), scale));
            painter.add(text);
        }
    }
}
