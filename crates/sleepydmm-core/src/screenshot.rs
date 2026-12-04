//! Pictures of a map, drawn on the CPU at 1 pixel per sprite pixel on a black background.
//!
//! It draws what a view shows (type filters, atom filter, multi-Z) but none of its overlays. A
//! picture of some tiles is the map cut along them: the smallest rectangle holding them, black
//! outside them.

use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use sleepydmm_env::Environment;
use sleepydmm_map::{Coord3, GridMap};

use crate::selection::Selection;
use crate::view::{
    AtomFilter, LookCache, Point, Quad, TILE_SIZE, Visibility, level_quads, tile_rect,
};

/// The most pixels a picture may have (1 GiB of memory): 512×512 tiles.
const MAX_PIXELS: u64 = 1 << 28;
/// Opacity of the black laid over the z-levels below the pictured one, as in the map view.
pub const MULTI_Z_SHADOW_ALPHA: u8 = 89;

/// What to picture.
pub struct Shot<'a> {
    /// The z-level. With `tiles`, theirs is pictured instead.
    pub z: i32,
    /// Draw the z-levels below, darkened.
    pub multi_z: bool,
    pub visibility: &'a Visibility,
    pub atom_filter: &'a AtomFilter,
    /// Only these tiles; the whole z-level if `None`.
    pub tiles: Option<&'a Selection>,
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
    if width * height > MAX_PIXELS {
        return Err(ScreenshotError::TooBig { width, height });
    }
    let mut picture = Picture {
        width: width as u32,
        height: height as u32,
        rgba: [0, 0, 0, 255].repeat((width * height) as usize),
    };

    let first = if shot.multi_z { 1 } else { z };
    for level in first..=z {
        if level == z && level > first {
            picture.darken(MULTI_Z_SHADOW_ALPHA);
        }
        let quads = level_quads(
            map,
            level,
            shot.visibility,
            shot.atom_filter,
            &mut |prefab| looks.look(env, prefab),
        );
        for quad in &quads {
            picture.draw(quad, area.min, looks);
        }
    }

    if let Some(tiles) = shot.tiles {
        for y in min.1..=max.1 {
            for x in min.0..=max.0 {
                if !tiles.contains(Coord3::new(x, y, z)) {
                    picture.blank(tile_rect(x, y, size).min - area.min);
                }
            }
        }
    }
    Ok(picture)
}

impl Picture {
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
                pixel.copy_from_slice(&[0, 0, 0, 255]);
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
