//! Map comments ([`crate::doc_comments`]) drawn into pixels for screenshots, as the map view writes
//! them: in egui's own font (Ubuntu Light), the name a bit bigger and gold above the desc, on a
//! dark rounded box, at 1 pixel per world pixel.

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, point};

use crate::doc_comments::{BOX_ALPHA, DocComment, MARGIN, TEXT_COLOR, TITLE_COLOR, TITLE_SCALE};

/// The font egui writes proportional text in.
pub(crate) fn font() -> FontRef<'static> {
    FontRef::try_from_slice(epaint_default_fonts::UBUNTU_LIGHT).expect("egui's font parses")
}

/// A comment drawn into pixels, to lay over a picture.
pub(crate) struct Writing {
    /// Its top left, in world pixels.
    pub left: i64,
    pub top: i64,
    pub width: usize,
    pub height: usize,
    /// RGBA, row by row from the top, the colours premultiplied by alpha.
    pub rgba: Vec<u8>,
}

/// A run of text in one size and colour, on one line.
struct Run<'a> {
    text: &'a str,
    size: f32,
    color: [u8; 3],
}

/// Draws a comment, or nothing if it has no text.
pub(crate) fn write(font: &FontRef, comment: &DocComment) -> Option<Writing> {
    let lines = lines(comment);
    if lines
        .iter()
        .all(|line| line.iter().all(|run| run.text.is_empty()))
    {
        return None;
    }
    // Each line's height and width, as egui lays them out: a row is as high as its tallest font.
    let heights: Vec<f32> = lines
        .iter()
        .map(|line| {
            line.iter()
                .map(|run| row_height(font, run.size))
                .fold(0.0, f32::max)
        })
        .collect();
    let width = lines
        .iter()
        .map(|line| line.iter().map(|run| run_width(font, run)).sum::<f32>())
        .fold(0.0, f32::max);
    let margin = comment.size * MARGIN;
    let box_width = width + 2.0 * margin;
    let box_height = heights.iter().sum::<f32>() + 2.0 * margin;
    let (left, top) = (comment.anchor.x.round(), comment.anchor.y.round());
    let mut writing = Writing {
        left: left as i64,
        top: top as i64,
        width: box_width.ceil() as usize,
        height: box_height.ceil() as usize,
        rgba: Vec::new(),
    };
    writing.rgba = vec![0; writing.width * writing.height * 4];
    writing.fill_box(box_width, box_height, margin);

    let mut row_top = margin;
    for (line, height) in lines.iter().zip(&heights) {
        let mut x = margin;
        for run in line {
            let scaled = font.as_scaled(px_scale(font, run.size));
            let baseline = row_top + scaled.ascent();
            let mut previous = None;
            for c in run.text.chars() {
                let id = scaled.glyph_id(c);
                if let Some(previous) = previous {
                    x += scaled.kern(previous, id);
                }
                let glyph = id.with_scale_and_position(scaled.scale(), point(x, baseline));
                if let Some(outline) = font.outline_glyph(glyph) {
                    let bounds = outline.px_bounds();
                    outline.draw(|gx, gy, coverage| {
                        let px = bounds.min.x as i64 + i64::from(gx);
                        let py = bounds.min.y as i64 + i64::from(gy);
                        writing.cover(px, py, run.color, coverage);
                    });
                }
                x += scaled.h_advance(id);
                previous = Some(id);
            }
        }
        row_top += height;
    }
    Some(writing)
}

/// The comment's lines, each its runs: the name's lines in the name's size, then the desc's.
fn lines(comment: &DocComment) -> Vec<Vec<Run<'_>>> {
    let title_size = comment.size * TITLE_SCALE;
    let mut lines: Vec<Vec<Run>> = Vec::new();
    if !comment.title.is_empty() {
        for text in comment.title.split('\n') {
            let run = Run {
                text,
                size: title_size,
                color: TITLE_COLOR,
            };
            lines.push(vec![run]);
        }
    }
    for (index, text) in comment.text.split('\n').enumerate() {
        let run = Run {
            text,
            size: comment.size,
            color: TEXT_COLOR,
        };
        // With no desc, egui still adds its empty run to the name's last line.
        match lines.last_mut() {
            Some(last) if index == 0 && comment.text.is_empty() => last.push(run),
            _ => lines.push(vec![run]),
        }
    }
    lines
}

/// The scale at which the font's em is `size` pixels, as egui sizes fonts.
fn px_scale(font: &FontRef, size: f32) -> PxScale {
    let units_per_em = font.units_per_em().unwrap_or(1000.0);
    PxScale::from(size * font.height_unscaled() / units_per_em)
}

fn row_height(font: &FontRef, size: f32) -> f32 {
    let scaled = font.as_scaled(px_scale(font, size));
    scaled.ascent() - scaled.descent() + scaled.line_gap()
}

fn run_width(font: &FontRef, run: &Run) -> f32 {
    let scaled = font.as_scaled(px_scale(font, run.size));
    let mut width = 0.0;
    let mut previous = None;
    for c in run.text.chars() {
        let id = scaled.glyph_id(c);
        if let Some(previous) = previous {
            width += scaled.kern(previous, id);
        }
        width += scaled.h_advance(id);
        previous = Some(id);
    }
    width
}

impl Writing {
    /// The dark box, `width` by `height` with corners rounded by `radius`, at the top left.
    fn fill_box(&mut self, width: f32, height: f32, radius: f32) {
        let radius = radius.min(width / 2.0).min(height / 2.0);
        for y in 0..self.height {
            for x in 0..self.width {
                // How far the pixel's centre is outside the rounded rectangle.
                let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                let dx = (radius - cx).max(cx - (width - radius)).max(0.0);
                let dy = (radius - cy).max(cy - (height - radius)).max(0.0);
                let outside = if dx > 0.0 && dy > 0.0 {
                    (dx * dx + dy * dy).sqrt() - radius
                } else {
                    // Along an edge: the distance past it.
                    (-cx).max(cx - width).max(-cy).max(cy - height)
                };
                let coverage = (0.5 - outside).clamp(0.0, 1.0);
                let at = (y * self.width + x) * 4;
                self.rgba[at + 3] = (coverage * f32::from(BOX_ALPHA)).round() as u8;
            }
        }
    }

    /// Lays `color` of opacity `coverage` (0 to 1) over the pixel at (x, y), if it is inside.
    fn cover(&mut self, x: i64, y: i64, color: [u8; 3], coverage: f32) {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return;
        }
        let t = coverage.clamp(0.0, 1.0);
        let at = (y as usize * self.width + x as usize) * 4;
        let pixel = &mut self.rgba[at..at + 4];
        for channel in 0..3 {
            let over = f32::from(color[channel]) * t;
            pixel[channel] = (over + f32::from(pixel[channel]) * (1.0 - t)).round() as u8;
        }
        pixel[3] = (255.0 * t + f32::from(pixel[3]) * (1.0 - t)).round() as u8;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Point;
    use sleepydmm_map::Coord3;

    fn comment(title: &str, text: &str) -> DocComment {
        DocComment {
            coord: Coord3::new(1, 1, 1),
            title: title.to_owned(),
            text: text.to_owned(),
            size: 16.0,
            anchor: Point::new(10.4, 20.6),
        }
    }

    #[test]
    fn a_box_with_the_text_in_it() {
        let font = font();
        let writing = write(&font, &comment("Title", "One.\nTwo.")).unwrap();
        assert_eq!((writing.left, writing.top), (10, 21));
        // Three lines, the first bigger, each about as high as the font size.
        assert!((50..90).contains(&writing.height), "{}", writing.height);
        assert!(writing.width > 2 * 8);
        // The corner is rounded off; the box inside is dark, see-through.
        assert_eq!(writing.rgba[3], 0);
        let middle = (writing.height / 2 * writing.width + 2) * 4;
        assert_eq!(writing.rgba[middle..middle + 4], [0, 0, 0, BOX_ALPHA]);
        // Some pixels are lit: gold and white.
        let pixels: Vec<&[u8]> = writing.rgba.chunks_exact(4).collect();
        assert!(pixels.iter().any(|p| p[0] > 200 && p[1] > 150 && p[2] < 50));
        assert!(
            pixels
                .iter()
                .any(|p| p[0] > 200 && p[1] > 200 && p[2] > 200)
        );
    }

    #[test]
    fn a_bigger_name_and_more_lines_are_taller() {
        let font = font();
        let one = write(&font, &comment("", "One.")).unwrap();
        let named = write(&font, &comment("Name", "One.")).unwrap();
        let two = write(&font, &comment("", "One.\nTwo.")).unwrap();
        assert!(named.height > one.height);
        assert!(two.height > one.height);
        assert!(write(&font, &comment("", "")).is_none());
        // A name alone is one line.
        let name = write(&font, &comment("Name", "")).unwrap();
        assert!(name.height < named.height);
    }
}
