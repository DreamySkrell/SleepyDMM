//! Shapes the tools place in one go: the Circle tool's ellipses.

use sleepydmm_map::Coord3;

/// The Circle tool's ellipse: its size in tiles, and how thick its band is (0: filled).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ellipse {
    pub width: u32,
    pub height: u32,
    pub band: u32,
}

impl Default for Ellipse {
    fn default() -> Ellipse {
        Ellipse {
            width: 7,
            height: 7,
            band: 1,
        }
    }
}

impl Ellipse {
    /// Largest width or height the tool takes, as no map is wider than 255 tiles.
    pub const MAX_SIZE: u32 = 255;

    /// The tiles of the ellipse centred on `centre` (on its z-level), whatever the map's size. An
    /// odd size is centred on the tile; an even one on its top right corner, so it is still
    /// `width` tiles wide.
    ///
    /// A tile is in the ellipse if its centre is. With a band, only tiles within `band` tiles of
    /// a tile outside the ellipse are kept, diagonals included, so a band of 1 is a ring joined
    /// along its sides (walls on it join up).
    pub fn tiles(&self, centre: Coord3) -> Vec<Coord3> {
        let (width, height) = (
            self.width.clamp(1, Self::MAX_SIZE) as i32,
            self.height.clamp(1, Self::MAX_SIZE) as i32,
        );
        let x0 = centre.x - (width - 1) / 2;
        let y0 = centre.y - (height - 1) / 2;
        // Radii in tiles, and the ellipse's centre as tile offsets from (x0, y0).
        let (rx, ry) = (width as f32 / 2.0, height as f32 / 2.0);
        let (cx, cy) = ((width - 1) as f32 / 2.0, (height - 1) as f32 / 2.0);
        let inside = |i: i32, j: i32| {
            if i < 0 || j < 0 || i >= width || j >= height {
                return false;
            }
            let dx = (i as f32 - cx) / rx;
            let dy = (j as f32 - cy) / ry;
            dx * dx + dy * dy <= 1.0
        };
        let band = self.band.min(Self::MAX_SIZE) as i32;
        let in_band = |i: i32, j: i32| {
            band == 0 || (-band..=band).any(|di| (-band..=band).any(|dj| !inside(i + di, j + dj)))
        };
        let mut tiles = Vec::new();
        for j in 0..height {
            for i in 0..width {
                if inside(i, j) && in_band(i, j) {
                    tiles.push(Coord3::new(x0 + i, y0 + j, centre.z));
                }
            }
        }
        tiles
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ellipse drawn as text, top row first: `#` for its tiles.
    fn draw(ellipse: Ellipse) -> Vec<String> {
        let tiles = ellipse.tiles(Coord3::new(0, 0, 1));
        let (w, h) = (ellipse.width as i32, ellipse.height as i32);
        let (x0, y0) = (-(w - 1) / 2, -(h - 1) / 2);
        (0..h)
            .rev()
            .map(|j| {
                (0..w)
                    .map(|i| {
                        let on = tiles.contains(&Coord3::new(x0 + i, y0 + j, 1));
                        if on { '#' } else { '.' }
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn filled_circle() {
        let ellipse = Ellipse {
            width: 5,
            height: 5,
            band: 0,
        };
        assert_eq!(draw(ellipse), [".###.", "#####", "#####", "#####", ".###."]);
    }

    #[test]
    fn a_band_of_one_is_a_ring_joined_along_its_sides() {
        let ellipse = Ellipse {
            width: 7,
            height: 7,
            band: 1,
        };
        assert_eq!(
            draw(ellipse),
            [
                "..###..", //
                ".##.##.", //
                "##...##", //
                "#.....#", //
                "##...##", //
                ".##.##.", //
                "..###..",
            ]
        );
    }

    #[test]
    fn a_wide_band_fills_it() {
        let ring = Ellipse {
            width: 5,
            height: 3,
            band: 3,
        };
        let filled = Ellipse { band: 0, ..ring };
        assert_eq!(draw(ring), draw(filled));
    }

    #[test]
    fn sizes_are_kept_and_centred() {
        for (width, height) in [(1, 1), (2, 2), (4, 3), (6, 9)] {
            let ellipse = Ellipse {
                width,
                height,
                band: 0,
            };
            let tiles = ellipse.tiles(Coord3::new(10, 10, 2));
            let xs: Vec<i32> = tiles.iter().map(|c| c.x).collect();
            let ys: Vec<i32> = tiles.iter().map(|c| c.y).collect();
            let span = |v: &[i32]| v.iter().max().unwrap() - v.iter().min().unwrap() + 1;
            assert_eq!(span(&xs), width as i32, "{width}x{height}");
            assert_eq!(span(&ys), height as i32, "{width}x{height}");
            assert!(tiles.contains(&Coord3::new(10, 10, 2)));
            assert!(tiles.iter().all(|c| c.z == 2));
        }
        // Even: the extra column and row are to the right and top.
        let two = Ellipse {
            width: 2,
            height: 2,
            band: 0,
        };
        let mut tiles = two.tiles(Coord3::new(1, 1, 1));
        tiles.sort();
        assert_eq!(
            tiles,
            [
                Coord3::new(1, 1, 1),
                Coord3::new(1, 2, 1),
                Coord3::new(2, 1, 1),
                Coord3::new(2, 2, 1)
            ]
        );
    }
}
