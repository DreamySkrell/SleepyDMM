//! Pictures of a map, drawn on the CPU at 1 pixel per sprite pixel on a black background.
//!
//! It draws what a view shows (type filters, atom filter, multi-Z) and the map comments of each
//! panel's level ([`crate::doc_comments`]; the levels below leave out their comments' sprites),
//! but none of its other overlays. A
//! picture of some tiles is the map cut along them: the smallest rectangle holding them, black
//! outside them. A picture of several z-levels ([`Levels`]) has one panel per level, from the
//! first up to the one shown: in a row if the pictured rectangle is no wider than tall, otherwise
//! in a column with the first level at the bottom.

use std::fs::File;
use std::io::BufWriter;
use std::ops::RangeInclusive;
use std::path::Path;

use sleepydmm_env::{DocComments, Environment};
use sleepydmm_map::{Coord3, GridMap, is_subtype};

use crate::comment_text::{self, Writing};
use crate::doc_comments::{doc_comments, without_comments};
use crate::selection::Selection;
use crate::view::{
    AtomFilter, LookCache, Point, Quad, TILE_SIZE, Visibility, level_quads, tile_rect,
};

/// The most pixels a picture may have (1 GiB of memory): 512×512 tiles.
const MAX_PIXELS: u64 = 1 << 28;
const BACKGROUND: [u8; 4] = [0, 0, 0, 255];
/// The space between the panels of several z-levels, in sprite pixels: a tile.
const GAP: u64 = TILE_SIZE as u64;
const GAP_COLOR: [u8; 4] = [48, 48, 48, 255];
/// Panels are drawn this many rows of pixels at a time (whole tiles), so that halving them needs
/// little memory beyond the picture's own.
const BAND: u64 = 32 * TILE_SIZE as u64;
/// Opacity of the black laid over the z-levels below the pictured one, as in the map view.
pub const MULTI_Z_SHADOW_ALPHA: u8 = 89;

/// What to picture.
pub struct Shot<'a> {
    /// The z-level. With `tiles`, theirs is pictured instead.
    pub z: i32,
    /// Which z-levels, up to that one.
    pub levels: Levels,
    /// With [`Levels::Current`]: draw the z-levels below, darkened.
    pub multi_z: bool,
    /// 16 pixels a tile instead of 32.
    pub half: bool,
    pub visibility: &'a Visibility,
    pub atom_filter: &'a AtomFilter,
    /// Only these tiles; the whole z-level if `None`. With several z-levels, the same tiles of
    /// each.
    pub tiles: Option<&'a Selection>,
    /// Types, with their subtypes, that aren't drawn, so that what is behind them shows.
    pub blank: &'a [String],
    /// Which atoms are map comments, to write them over the picture as the view does.
    pub comments: Option<&'a DocComments>,
}

/// Which z-levels a picture is of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Levels {
    /// The one shown.
    #[default]
    Current,
    /// Each from the first to the one shown, alone.
    Separate,
    /// Each from the first to the one shown, over those below it.
    Stacked,
}

impl Levels {
    pub const ALL: [Levels; 3] = [Levels::Current, Levels::Separate, Levels::Stacked];

    /// A stable name, for settings.
    pub fn id(self) -> &'static str {
        match self {
            Levels::Current => "current",
            Levels::Separate => "separate",
            Levels::Stacked => "stacked",
        }
    }

    pub fn from_id(id: &str) -> Option<Levels> {
        Levels::ALL.into_iter().find(|levels| levels.id() == id)
    }
}

/// An opaque image.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    /// RGBA, row by row from the top.
    pub rgba: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum ScreenshotError {
    #[error("there are no tiles to picture")]
    Empty,
    #[error("a picture of {width}×{height} pixels is too big")]
    TooBig { width: u64, height: u64 },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Png(#[from] png::EncodingError),
}

/// Pictures the map.
pub fn render(
    map: &GridMap,
    shot: &Shot,
    env: &Environment,
    looks: &mut LookCache,
) -> Result<Picture, ScreenshotError> {
    let size = map.size();
    let z = shot.tiles.and_then(Selection::z).unwrap_or(shot.z);
    if !(1..=size.z).contains(&z) {
        return Err(ScreenshotError::Empty);
    }
    // The corners of the pictured rectangle, in tiles.
    let (min, max) = match shot.tiles {
        None => ((1, 1), (size.x, size.y)),
        Some(tiles) => {
            let inside = tiles
                .tiles()
                .filter(|c| (1..=size.x).contains(&c.x) && (1..=size.y).contains(&c.y));
            let mut bounds: Option<((i32, i32), (i32, i32))> = None;
            for c in inside {
                let (min, max) = bounds.unwrap_or(((c.x, c.y), (c.x, c.y)));
                bounds = Some((
                    (min.0.min(c.x), min.1.min(c.y)),
                    (max.0.max(c.x), max.1.max(c.y)),
                ));
            }
            bounds.ok_or(ScreenshotError::Empty)?
        }
    };
    let area = tile_rect(min.0, max.1, size).union(&tile_rect(max.0, min.1, size));
    let (width, height) = (area.width() as u64, area.height() as u64);

    // The panels: each the levels drawn in it, the last on top.
    let panels: Vec<RangeInclusive<i32>> = match shot.levels {
        Levels::Current => {
            let first = if shot.multi_z { 1 } else { z };
            std::iter::once(first..=z).collect()
        }
        Levels::Separate => (1..=z).map(|level| level..=level).collect(),
        Levels::Stacked => (1..=z).map(|level| 1..=level).collect(),
    };
    let count = panels.len() as u64;
    let row = width <= height;
    let scale = if shot.half { 2 } else { 1 };
    let (panel_width, panel_height) = (width / scale, height / scale);
    let gap = GAP / scale;
    let along = |panel: u64| count * panel + (count - 1) * gap;
    let (total_width, total_height) = if row {
        (along(panel_width), panel_height)
    } else {
        (panel_width, along(panel_height))
    };
    if total_width * total_height > MAX_PIXELS {
        return Err(ScreenshotError::TooBig {
            width: total_width,
            height: total_height,
        });
    }

    let lowest = panels.iter().map(|panel| *panel.start()).min().unwrap_or(z);
    let quads: Vec<Vec<Quad>> = (lowest..=z)
        .map(|level| {
            level_quads(
                map,
                level,
                shot.visibility,
                shot.atom_filter,
                &mut |map, coord, prefab| {
                    let mut look = looks.look_at(env, map, coord, prefab);
                    if shot.blank.iter().any(|path| is_subtype(&prefab.path, path)) {
                        look.slot = None;
                    }
                    look
                },
            )
        })
        .collect();
    // The same without map comments, for levels drawn below another; `None` where nothing differs.
    let below: Vec<Option<Vec<Quad>>> = (lowest..=z)
        .zip(&quads)
        .map(|(level, quads)| {
            shot.comments
                .and_then(|config| without_comments(map, level, config, quads))
        })
        .collect();

    let font = shot.comments.map(|_| comment_text::font());
    let mut picture = Picture::filled(total_width as u32, total_height as u32, GAP_COLOR);
    for (index, panel) in (0..count).zip(&panels) {
        // The comments of the panel's level, as the view shows those of the level on show; with
        // `tiles`, those on them.
        let level = *panel.end();
        let writings: Vec<Writing> = match (shot.comments, &font) {
            (Some(config), Some(font)) => {
                doc_comments(map, level, env, config, shot.visibility, shot.atom_filter)
                    .iter()
                    .filter(|comment| {
                        let c = comment.coord;
                        shot.tiles
                            .is_none_or(|tiles| tiles.contains(Coord3::new(c.x, c.y, z)))
                    })
                    .filter_map(|comment| comment_text::write(font, comment))
                    .collect()
            }
            _ => Vec::new(),
        };
        let (left, top) = if row {
            (index * (panel_width + gap), 0)
        } else {
            (0, (count - 1 - index) * (panel_height + gap))
        };
        for from in (0..height).step_by(BAND as usize) {
            let rows = BAND.min(height - from);
            let origin = area.min + Point::new(0.0, from as f32);
            let mut band = Picture::filled(width as u32, rows as u32, BACKGROUND);
            for level in panel.clone() {
                if level == *panel.end() && level > *panel.start() {
                    band.darken(MULTI_Z_SHADOW_ALPHA);
                }
                let at = (level - lowest) as usize;
                let level_quads = match &below[at] {
                    Some(below) if level < *panel.end() => below,
                    _ => &quads[at],
                };
                for quad in level_quads {
                    band.draw(quad, origin, looks);
                }
            }
            if let Some(tiles) = shot.tiles {
                let highest = max.1 - (from / TILE_SIZE as u64) as i32;
                let lines = (rows / TILE_SIZE as u64) as i32;
                for y in highest - lines + 1..=highest {
                    for x in min.0..=max.0 {
                        if !tiles.contains(Coord3::new(x, y, z)) {
                            band.blank(tile_rect(x, y, size).min - origin);
                        }
                    }
                }
            }
            for writing in &writings {
                band.lay(writing, origin);
            }
            if shot.half {
                band = band.halved();
            }
            picture.paste(&band, left as u32, (top + from / scale) as u32);
        }
    }
    Ok(picture)
}

impl Picture {
    fn filled(width: u32, height: u32, color: [u8; 4]) -> Picture {
        Picture {
            width,
            height,
            rgba: color.repeat(width as usize * height as usize),
        }
    }

    /// Copies `part` over the picture, its top left at (left, top). It must be inside.
    fn paste(&mut self, part: &Picture, left: u32, top: u32) {
        let row = part.width as usize * 4;
        for (y, pixels) in part.rgba.chunks_exact(row).enumerate() {
            let start = ((top as usize + y) * self.width as usize + left as usize) * 4;
            self.rgba[start..start + row].copy_from_slice(pixels);
        }
    }

    /// The pixel at (x, y), from the top left.
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = (y as usize * self.width as usize + x as usize) * 4;
        self.rgba[at..at + 4].try_into().expect("four bytes")
    }

    /// Draws a quad over the picture, whose top left is at `origin` in world pixels, blending as
    /// the map view does.
    fn draw(&mut self, quad: &Quad, origin: Point, looks: &LookCache) {
        let atlas = looks.sprites().atlas();
        let page_size = atlas.page_size() as usize;
        let source = atlas.pages()[quad.page].pixels();
        // Quads are on whole pixels, one per sprite pixel.
        let corner = quad.rect.min - origin;
        let (left, top) = (corner.x as i64, corner.y as i64);
        let u = (quad.uv[0] * page_size as f32).round() as usize;
        let v = (quad.uv[1] * page_size as f32).round() as usize;
        let columns = (-left).max(0)..(quad.rect.width() as i64).min(i64::from(self.width) - left);
        let rows = (-top).max(0)..(quad.rect.height() as i64).min(i64::from(self.height) - top);
        for row in rows {
            for column in columns.clone() {
                let from = ((v + row as usize) * page_size + u + column as usize) * 4;
                let alpha = mul(source[from + 3], quad.color[3]);
                if alpha == 0 {
                    continue;
                }
                let to =
                    ((top + row) as usize * self.width as usize + (left + column) as usize) * 4;
                for channel in 0..3 {
                    let color = mul(source[from + channel], quad.color[channel]);
                    let under = self.rgba[to + channel];
                    self.rgba[to + channel] = mix(color, under, alpha);
                }
            }
        }
    }

    /// Lays a comment over the picture, whose top left is at `origin` in world pixels.
    fn lay(&mut self, writing: &Writing, origin: Point) {
        let left = writing.left - origin.x as i64;
        let top = writing.top - origin.y as i64;
        let columns = (-left).max(0)..(writing.width as i64).min(i64::from(self.width) - left);
        let rows = (-top).max(0)..(writing.height as i64).min(i64::from(self.height) - top);
        for row in rows {
            for column in columns.clone() {
                let from = (row as usize * writing.width + column as usize) * 4;
                let over = &writing.rgba[from..from + 4];
                let to =
                    ((top + row) as usize * self.width as usize + (left + column) as usize) * 4;
                for channel in 0..3 {
                    // `over` is premultiplied.
                    let under = mul(self.rgba[to + channel], 255 - over[3]);
                    self.rgba[to + channel] = over[channel].saturating_add(under);
                }
            }
        }
    }

    /// Lays black of this opacity over everything.
    fn darken(&mut self, alpha: u8) {
        for pixel in self.rgba.chunks_exact_mut(4) {
            for channel in &mut pixel[..3] {
                *channel = mix(0, *channel, alpha);
            }
        }
    }

    /// Blackens the tile whose top left is at `corner` in the picture. It must be inside.
    fn blank(&mut self, corner: Point) {
        let (left, top) = (corner.x as usize, corner.y as usize);
        let tile = TILE_SIZE as usize;
        for row in top..top + tile {
            let start = (row * self.width as usize + left) * 4;
            for pixel in self.rgba[start..start + tile * 4].chunks_exact_mut(4) {
                pixel.copy_from_slice(&BACKGROUND);
            }
        }
    }

    /// The picture at half the size, each pixel the average of four. Odd last rows and columns
    /// are dropped.
    pub fn halved(&self) -> Picture {
        let (width, height) = (self.width / 2, self.height / 2);
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                let four = [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .map(|(dx, dy)| self.pixel(2 * x + dx, 2 * y + dy));
                for channel in 0..4 {
                    let sum: u32 = four.iter().map(|pixel| u32::from(pixel[channel])).sum();
                    rgba.push(((sum + 2) / 4) as u8);
                }
            }
        }
        Picture {
            width,
            height,
            rgba,
        }
    }

    /// Writes the picture as a PNG file.
    pub fn save_png(&self, path: &Path) -> Result<(), ScreenshotError> {
        let rgb: Vec<u8> = self
            .rgba
            .chunks_exact(4)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect();
        let file = BufWriter::new(File::create(path)?);
        let mut encoder = png::Encoder::new(file, self.width, self.height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgb)?;
        writer.finish()?;
        Ok(())
    }
}

/// `a * b / 255`, rounded.
fn mul(a: u8, b: u8) -> u8 {
    ((u32::from(a) * u32::from(b) + 127) / 255) as u8
}

/// `over` of opacity `alpha` on `under`.
fn mix(over: u8, under: u8, alpha: u8) -> u8 {
    let (over, under, alpha) = (u32::from(over), u32::from(under), u32::from(alpha));
    ((over * alpha + under * (255 - alpha) + 127) / 255) as u8
}
