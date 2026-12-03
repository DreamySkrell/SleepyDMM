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

/// Icon files plus the atlas their frames are packed into.
pub struct SpriteAtlas {
    icons: IconCache,
    atlas: Atlas,
    slots: HashMap<Sprite, Option<AtlasSlot>>,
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
