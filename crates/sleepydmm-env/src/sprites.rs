//! Sprites for map instances, packed into an [`Atlas`] as they're first drawn.

use std::collections::HashMap;
use std::path::Path;

use crate::atlas::{Atlas, AtlasSlot};
use crate::icons::{IconCache, Sprite, SpriteError};
use crate::render::RenderVars;

/// Size of the placeholder drawn for a missing icon or state, as StrongDMM's.
pub const PLACEHOLDER_SIZE: u32 = 32;

/// What to draw for an atom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpriteSlot {
    /// Its sprite, at this place in the atlas.
    Sprite(AtlasSlot),
    /// Its icon or state is missing, or too big for a page: draw the placeholder.
    Placeholder(AtlasSlot, SpriteError),
    /// It has no icon: draw nothing.
    None,
}

impl SpriteSlot {
    /// The atlas slot to draw, if any.
    pub fn slot(self) -> Option<AtlasSlot> {
        match self {
            SpriteSlot::Sprite(slot) | SpriteSlot::Placeholder(slot, _) => Some(slot),
            SpriteSlot::None => None,
        }
    }
}

/// One frame of a [composite](SpriteAtlas::composite) sprite.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Layer {
    pub icon: String,
    /// Exactly this state; there is no fallback to the `""` state.
    pub icon_state: String,
    /// The frame of this direction (BYOND's, e.g. 2 for south); a state with fewer directions
    /// gives its south frame.
    pub dir: i32,
    /// Multiplied into the frame, alpha too.
    pub color: [u8; 4],
}

impl Layer {
    /// The south frame of `icon_state`, untinted.
    pub fn new(icon: &str, icon_state: &str) -> Layer {
        Layer {
            icon: icon.to_owned(),
            icon_state: icon_state.to_owned(),
            dir: crate::render::SOUTH,
            color: [255; 4],
        }
    }
}

/// Icon files plus the atlas their frames are packed into.
pub struct SpriteAtlas {
    icons: IconCache,
    atlas: Atlas,
    slots: HashMap<Sprite, Option<AtlasSlot>>,
    composites: HashMap<Vec<Layer>, Option<AtlasSlot>>,
    placeholder: AtlasSlot,
}

impl SpriteAtlas {
    /// `root` is the folder icon paths are relative to (the `.dme`'s folder). Pages are
    /// `page_size` pixels square; 4096 is safe on any GPU egui runs on.
    pub fn new(root: &Path, page_size: u32) -> SpriteAtlas {
        let mut atlas = Atlas::new(page_size);
        let placeholder = atlas
            .insert(PLACEHOLDER_SIZE, PLACEHOLDER_SIZE, placeholder_row)
            .expect("page size is at least the placeholder's");
        SpriteAtlas {
            icons: IconCache::new(root),
            atlas,
            slots: HashMap::new(),
            composites: HashMap::new(),
            placeholder,
        }
    }

    pub fn icons(&mut self) -> &mut IconCache {
        &mut self.icons
    }

    pub fn atlas(&self) -> &Atlas {
        &self.atlas
    }

    /// The pages changed since the last call; see [`Atlas::take_dirty`].
    pub fn take_dirty(&mut self) -> Vec<(usize, crate::atlas::Region)> {
        self.atlas.take_dirty()
    }

    pub fn placeholder(&self) -> AtlasSlot {
        self.placeholder
    }

    /// The sprite for an atom with these render vars, packing it into the atlas if it's new.
    pub fn slot(&mut self, vars: &RenderVars) -> SpriteSlot {
        let Some(icon) = &vars.icon else {
            return SpriteSlot::None;
        };
        let sprite = match self.icons.sprite(icon, &vars.icon_state, vars.dir) {
            Ok(sprite) => sprite,
            Err(error) => return SpriteSlot::Placeholder(self.placeholder, error),
        };
        let slot = match self.slots.get(&sprite) {
            Some(&slot) => slot,
            None => {
                let slot = self.pack(sprite);
                self.slots.insert(sprite, slot);
                slot
            }
        };
        match slot {
            Some(slot) => SpriteSlot::Sprite(slot),
            None => SpriteSlot::Placeholder(self.placeholder, SpriteError::BadIcon),
        }
    }

    /// One sprite made of frames drawn over each other in order, each tinted by its colour, as
    /// BYOND draws overlays; packed into the atlas once. Missing frames, and frames of another
    /// size than the first one found, are left out. `None` if no frame is found.
    pub fn composite(&mut self, layers: &[Layer]) -> Option<AtlasSlot> {
        if let Some(&slot) = self.composites.get(layers) {
            return slot;
        }
        let slot = self.pack_composite(layers);
        self.composites.insert(layers.to_vec(), slot);
        slot
    }

    fn pack_composite(&mut self, layers: &[Layer]) -> Option<AtlasSlot> {
        let mut size = None;
        let mut pixels: Vec<[f32; 4]> = Vec::new();
        for layer in layers {
            let Some(sprite) = self
                .icons
                .exact_sprite(&layer.icon, &layer.icon_state, layer.dir)
            else {
                continue;
            };
            let (x, y, width, height) = self.icons.rect(sprite);
            let image = &self.icons.get(sprite.icon).image;
            if x + width > image.width || y + height > image.height {
                continue;
            }
            let Some(source) = image.data.as_slice() else {
                continue;
            };
            match size {
                None => {
                    size = Some((width, height));
                    pixels = vec![[0.0; 4]; (width * height) as usize];
                }
                Some(size) if size != (width, height) => continue,
                Some(_) => {}
            }
            let tint = layer.color.map(|c| c as f32 / 255.0);
            for row in 0..height {
                let start = ((y + row) * image.width + x) as usize;
                let line = &source[start..start + width as usize];
                for (column, pixel) in line.iter().enumerate() {
                    let bytes = pixel.as_bytes();
                    let [r, g, b, a] =
                        [bytes[0], bytes[1], bytes[2], bytes[3]].map(|c| c as f32 / 255.0);
                    let out = &mut pixels[(row * width) as usize + column];
                    *out = over([r * tint[0], g * tint[1], b * tint[2], a * tint[3]], *out);
                }
            }
        }
        let (width, height) = size?;
        self.atlas.insert(width, height, |row, target| {
            let line = &pixels[(row * width) as usize..((row + 1) * width) as usize];
            for (out, pixel) in target.chunks_exact_mut(4).zip(line) {
                for (byte, value) in out.iter_mut().zip(pixel) {
                    *byte = (value * 255.0).round() as u8;
                }
            }
        })
    }

    fn pack(&mut self, sprite: Sprite) -> Option<AtlasSlot> {
        let (x, y, width, height) = self.icons.rect(sprite);
        let image = &self.icons.get(sprite.icon).image;
        // A sheet whose size isn't a multiple of its frame size can have a cut-off last frame.
        if x + width > image.width || y + height > image.height {
            return None;
        }
        let pixels = image.data.as_slice()?;
        self.atlas.insert(width, height, |row, target| {
            let start = ((y + row) * image.width + x) as usize;
            for (out, pixel) in target
                .chunks_exact_mut(4)
                .zip(&pixels[start..start + width as usize])
            {
                out.copy_from_slice(pixel.as_bytes());
            }
        })
    }
}

/// `top` drawn over `bottom`, both unpremultiplied RGBA from 0 to 1.
fn over(top: [f32; 4], bottom: [f32; 4]) -> [f32; 4] {
    let alpha = top[3] + bottom[3] * (1.0 - top[3]);
    if alpha <= 0.0 {
        return [0.0; 4];
    }
    let mix = |i: usize| (top[i] * top[3] + bottom[i] * bottom[3] * (1.0 - top[3])) / alpha;
    [mix(0), mix(1), mix(2), alpha]
}

/// A magenta and black checkerboard with an 8-pixel square.
fn placeholder_row(row: u32, target: &mut [u8]) {
    for (column, out) in target.chunks_exact_mut(4).enumerate() {
        let magenta = (column as u32 / 8 + row / 8).is_multiple_of(2);
        out.copy_from_slice(if magenta {
            &[255, 0, 255, 255]
        } else {
            &[0, 0, 0, 255]
        });
    }
}
