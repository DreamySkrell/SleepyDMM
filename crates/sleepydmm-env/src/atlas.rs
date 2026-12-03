//! A texture atlas packed on the CPU: sprites are copied onto square pages as they are first
//! needed, and the pages that changed are reported so the UI can upload just those parts.
//!
//! Packing is by shelves (rows): a sprite goes on the lowest shelf tall enough that has room,
//! else a new shelf, else a new page. Each sprite gets a transparent 1-pixel gutter so that
//! filtering never picks up its neighbours.

/// Gutter around each sprite, in pixels.
const GUTTER: u32 = 1;

/// Where a sprite is in the atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AtlasSlot {
    pub page: usize,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl AtlasSlot {
    /// Texture coordinates `[min_x, min_y, max_x, max_y]` (0 to 1) on a page of this size.
    pub fn uv(&self, page_size: u32) -> [f32; 4] {
        let size = page_size as f32;
        [
            self.x as f32 / size,
            self.y as f32 / size,
            (self.x + self.width) as f32 / size,
            (self.y + self.height) as f32 / size,
        ]
    }
}

/// A rectangle of a page, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Region {
    fn union(self, other: Region) -> Region {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Region {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }
}

/// One square page of the atlas.
pub struct Page {
    /// RGBA, row by row from the top.
    pixels: Vec<u8>,
    shelves: Vec<Shelf>,
    /// Top of the space below the last shelf.
    free_y: u32,
    /// The part changed since the last [`Atlas::take_dirty`], if any.
    dirty: Option<Region>,
}

struct Shelf {
    y: u32,
    height: u32,
    free_x: u32,
}

impl Page {
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
}

pub struct Atlas {
    page_size: u32,
    pages: Vec<Page>,
}

impl Atlas {
    pub fn new(page_size: u32) -> Atlas {
        Atlas {
            page_size,
            pages: Vec::new(),
        }
    }

    pub fn page_size(&self) -> u32 {
        self.page_size
    }

    pub fn pages(&self) -> &[Page] {
        &self.pages
    }

    /// Adds a `width` x `height` sprite. `fill(row, pixels)` writes one row of it (RGBA, `width *
    /// 4` bytes; row 0 is the top). `None` if the sprite doesn't fit on a page.
    pub fn insert(
        &mut self,
        width: u32,
        height: u32,
        mut fill: impl FnMut(u32, &mut [u8]),
    ) -> Option<AtlasSlot> {
        let (page, x, y) = self.allocate(width + 2 * GUTTER, height + 2 * GUTTER)?;
        let (x, y) = (x + GUTTER, y + GUTTER);
        let stride = self.page_size as usize * 4;
        let target = &mut self.pages[page];
        for row in 0..height {
            let start = (y + row) as usize * stride + x as usize * 4;
            fill(row, &mut target.pixels[start..start + width as usize * 4]);
        }
        let region = Region {
            x,
            y,
            width,
            height,
        };
        target.dirty = Some(match target.dirty {
            Some(dirty) => dirty.union(region),
            None => region,
        });
        Some(AtlasSlot {
            page,
            x,
            y,
            width,
            height,
        })
    }

    /// The pages changed since the last call, each with the region that changed. A new page is
    /// reported here too; the UI creates its texture then.
    pub fn take_dirty(&mut self) -> Vec<(usize, Region)> {
        self.pages
            .iter_mut()
            .enumerate()
            .filter_map(|(index, page)| page.dirty.take().map(|region| (index, region)))
            .collect()
    }

    /// Finds space for a `width` x `height` box: (page, x, y).
    fn allocate(&mut self, width: u32, height: u32) -> Option<(usize, u32, u32)> {
        let size = self.page_size;
        if width > size || height > size {
            return None;
        }
        for (index, page) in self.pages.iter_mut().enumerate() {
            if let Some((x, y)) = Self::allocate_on(page, size, width, height) {
                return Some((index, x, y));
            }
        }
        self.pages.push(Page {
            pixels: vec![0; size as usize * size as usize * 4],
            shelves: Vec::new(),
            free_y: 0,
            dirty: None,
        });
        let index = self.pages.len() - 1;
        let (x, y) = Self::allocate_on(&mut self.pages[index], size, width, height)?;
        Some((index, x, y))
    }

    fn allocate_on(page: &mut Page, size: u32, width: u32, height: u32) -> Option<(u32, u32)> {
        // The shortest shelf it fits on, so tall shelves stay free for tall sprites.
        let shelf = page
            .shelves
            .iter_mut()
            .filter(|shelf| shelf.height >= height && size - shelf.free_x >= width)
            .min_by_key(|shelf| shelf.height);
        if let Some(shelf) = shelf {
            let x = shelf.free_x;
            shelf.free_x += width;
            return Some((x, shelf.y));
        }
        if size - page.free_y < height {
            return None;
        }
        let y = page.free_y;
        page.free_y += height;
        page.shelves.push(Shelf {
            y,
            height,
            free_x: width,
        });
        Some((0, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(atlas: &mut Atlas, width: u32, height: u32, value: u8) -> Option<AtlasSlot> {
        atlas.insert(width, height, |_, row| row.fill(value))
    }

    fn pixel(atlas: &Atlas, page: usize, x: u32, y: u32) -> u8 {
        atlas.pages()[page].pixels()[(y * atlas.page_size() + x) as usize * 4]
    }

    #[test]
    fn sprites_do_not_overlap_and_keep_a_gutter() {
        let mut atlas = Atlas::new(128);
        let mut slots = Vec::new();
        for (i, (w, h)) in [(32, 32), (32, 32), (64, 64), (32, 16), (32, 32)]
            .into_iter()
            .enumerate()
        {
            slots.push(solid(&mut atlas, w, h, i as u8 + 1).unwrap());
        }
        for (i, a) in slots.iter().enumerate() {
            for b in &slots[i + 1..] {
                if a.page != b.page {
                    continue;
                }
                let apart = a.x + a.width + GUTTER <= b.x
                    || b.x + b.width + GUTTER <= a.x
                    || a.y + a.height + GUTTER <= b.y
                    || b.y + b.height + GUTTER <= a.y;
                assert!(apart, "{a:?} and {b:?} overlap");
            }
            // Each sprite's pixels hold its own value, and its gutter is transparent.
            assert_eq!(pixel(&atlas, a.page, a.x, a.y), i as u8 + 1);
            assert_eq!(
                pixel(&atlas, a.page, a.x + a.width - 1, a.y + a.height - 1),
                i as u8 + 1
            );
            assert_eq!(pixel(&atlas, a.page, a.x - 1, a.y), 0);
        }
    }

    #[test]
    fn full_pages_spill_onto_new_ones() {
        let mut atlas = Atlas::new(64);
        // 34x34 with gutters: one per page row and column.
        let a = solid(&mut atlas, 32, 32, 1).unwrap();
        let b = solid(&mut atlas, 32, 32, 2).unwrap();
        assert_eq!((a.page, b.page), (0, 1));
        assert!(solid(&mut atlas, 64, 64, 3).is_none(), "too big for a page");
    }

    #[test]
    fn short_sprites_use_short_shelves() {
        let mut atlas = Atlas::new(256);
        let tall = solid(&mut atlas, 32, 64, 1).unwrap();
        let short = solid(&mut atlas, 32, 16, 2).unwrap();
        // The 16-high sprite shares the 64-high shelf, since no shorter one exists...
        assert_eq!(short.y, tall.y);
        // ...but a fresh 16-high shelf is preferred once there is one.
        let wide = solid(&mut atlas, 200, 16, 3).unwrap();
        assert_ne!(
            wide.y, tall.y,
            "too wide for the tall shelf's remaining room"
        );
        let next = solid(&mut atlas, 8, 16, 4).unwrap();
        assert_eq!(next.y, wide.y);
    }

    #[test]
    fn dirty_regions_cover_new_sprites_once() {
        let mut atlas = Atlas::new(128);
        assert!(atlas.take_dirty().is_empty());
        let a = solid(&mut atlas, 32, 32, 1).unwrap();
        let b = solid(&mut atlas, 16, 16, 2).unwrap();
        let dirty = atlas.take_dirty();
        assert_eq!(dirty.len(), 1);
        let (page, region) = dirty[0];
        assert_eq!(page, 0);
        for slot in [a, b] {
            assert!(region.x <= slot.x && slot.x + slot.width <= region.x + region.width);
            assert!(region.y <= slot.y && slot.y + slot.height <= region.y + region.height);
        }
        assert!(atlas.take_dirty().is_empty());
    }

    #[test]
    fn uv_covers_the_slot() {
        let slot = AtlasSlot {
            page: 0,
            x: 64,
            y: 32,
            width: 32,
            height: 64,
        };
        assert_eq!(slot.uv(128), [0.5, 0.25, 0.75, 0.75]);
    }
}
