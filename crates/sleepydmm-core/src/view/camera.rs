//! Where the map view looks: pan and zoom, and converting between screen, world and tiles.
//!
//! Zoom goes in steps of √2 around the mouse, as in StrongDMM (`canvas_camera.go`). It is kept as
//! a step count, so that zooming back always lands exactly on 1:1 and other powers of two.

use sleepydmm_map::Coord3;

use super::geom::{Point, Rect};

/// Size of a tile in world pixels (BYOND's default `world.icon_size`).
pub const TILE_SIZE: f32 = 32.0;

/// Zoom steps are √2 apart: two steps double the size.
pub const MIN_ZOOM_STEP: i32 = -12;
pub const MAX_ZOOM_STEP: i32 = 8;

/// Pan and zoom of a map view. Screen coordinates are relative to the view's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Screen position of the world origin.
    pub pan: Point,
    step: i32,
}

impl Default for Camera {
    fn default() -> Camera {
        Camera {
            pan: Point::ZERO,
            step: 0,
        }
    }
}

impl Camera {
    /// Screen pixels per world pixel.
    pub fn zoom(&self) -> f32 {
        zoom_of(self.step)
    }

    /// The zoom as a step count: 0 is 1:1, each step is √2.
    pub fn step(&self) -> i32 {
        self.step
    }

    pub fn world_to_screen(&self, world: Point) -> Point {
        self.pan + world * self.zoom()
    }

    pub fn screen_to_world(&self, screen: Point) -> Point {
        (screen - self.pan) * (1.0 / self.zoom())
    }

    /// The part of the world a view of this size shows.
    pub fn visible_world(&self, view_size: Point) -> Rect {
        Rect {
            min: self.screen_to_world(Point::ZERO),
            max: self.screen_to_world(view_size),
        }
    }

    /// Moves the view by a screen distance (dragging the map).
    pub fn pan_by(&mut self, delta: Point) {
        self.pan = self.pan + delta;
    }

    /// Zooms in (`steps > 0`) or out, keeping the world point under `anchor` (a screen point) in
    /// place. Clamped to [`MIN_ZOOM_STEP`]..=[`MAX_ZOOM_STEP`].
    pub fn zoom_at(&mut self, anchor: Point, steps: i32) {
        let step = (self.step + steps).clamp(MIN_ZOOM_STEP, MAX_ZOOM_STEP);
        let world = self.screen_to_world(anchor);
        self.step = step;
        self.pan = anchor - world * self.zoom();
    }

    /// Zooms to the largest step at which the whole map fits the view, and centres it.
    pub fn fit(&mut self, view_size: Point, map_size: Coord3) {
        let world = map_world_size(map_size);
        let mut step = MAX_ZOOM_STEP;
        while step > MIN_ZOOM_STEP
            && (world.x * zoom_of(step) > view_size.x || world.y * zoom_of(step) > view_size.y)
        {
            step -= 1;
        }
        self.step = step;
        self.pan = (view_size - world * self.zoom()) * 0.5;
    }

    /// Moves the view so that this world point is in its centre.
    pub fn center_on(&mut self, world: Point, view_size: Point) {
        self.pan = view_size * 0.5 - world * self.zoom();
    }
}

fn zoom_of(step: i32) -> f32 {
    2f32.powf(step as f32 / 2.0)
}

/// Size of the map in world pixels.
pub fn map_world_size(map_size: Coord3) -> Point {
    Point::new(map_size.x as f32 * TILE_SIZE, map_size.y as f32 * TILE_SIZE)
}

/// World rectangle covered by tile `(x, y)` (1-based; y = 1 is the bottom row).
pub fn tile_rect(x: i32, y: i32, map_size: Coord3) -> Rect {
    Rect::from_min_size(
        Point::new(
            (x - 1) as f32 * TILE_SIZE,
            (map_size.y - y) as f32 * TILE_SIZE,
        ),
        Point::new(TILE_SIZE, TILE_SIZE),
    )
}

/// The tile `(x, y)` at a world point, or `None` outside the map.
pub fn tile_at(world: Point, map_size: Coord3) -> Option<(i32, i32)> {
    let x = (world.x / TILE_SIZE).floor() as i32 + 1;
    let y = map_size.y - (world.y / TILE_SIZE).floor() as i32;
    let inside = (1..=map_size.x).contains(&x) && (1..=map_size.y).contains(&y);
    inside.then_some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        (a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3
    }

    #[test]
    fn tiles() {
        let size = Coord3::new(10, 5, 1);
        // The top-left corner of the world is the top-left of the top row.
        assert_eq!(tile_at(Point::new(0.0, 0.0), size), Some((1, 5)));
        assert_eq!(tile_at(Point::new(31.9, 31.9), size), Some((1, 5)));
        assert_eq!(tile_at(Point::new(32.0, 32.0), size), Some((2, 4)));
        assert_eq!(tile_at(Point::new(319.0, 159.0), size), Some((10, 1)));
        assert_eq!(tile_at(Point::new(320.0, 10.0), size), None);
        assert_eq!(tile_at(Point::new(10.0, 160.0), size), None);
        assert_eq!(tile_at(Point::new(-0.1, 10.0), size), None);
        assert_eq!(tile_at(Point::new(10.0, -0.1), size), None);
        for (x, y) in [(1, 1), (3, 2), (10, 5)] {
            let rect = tile_rect(x, y, size);
            assert_eq!(tile_at(rect.min, size), Some((x, y)));
            assert_eq!(rect.width(), TILE_SIZE);
        }
    }

    #[test]
    fn screen_and_world() {
        let mut camera = Camera {
            pan: Point::new(100.0, 50.0),
            step: 2,
        };
        assert_eq!(camera.zoom(), 2.0);
        let world = Point::new(16.0, 8.0);
        let screen = camera.world_to_screen(world);
        assert_eq!(screen, Point::new(132.0, 66.0));
        assert!(close(camera.screen_to_world(screen), world));

        camera.pan_by(Point::new(-10.0, 4.0));
        assert_eq!(camera.world_to_screen(world), Point::new(122.0, 70.0));

        let visible = camera.visible_world(Point::new(200.0, 100.0));
        assert!(close(visible.min, Point::new(-45.0, -27.0)));
        assert!(close(visible.max, Point::new(55.0, 23.0)));
    }

    #[test]
    fn zoom_keeps_anchor() {
        let mut camera = Camera::default();
        let anchor = Point::new(123.0, 45.0);
        let world = camera.screen_to_world(anchor);
        camera.zoom_at(anchor, 3);
        assert!((camera.zoom() - 2f32.powf(1.5)).abs() < 1e-5);
        assert!(close(camera.world_to_screen(world), anchor));
        camera.zoom_at(anchor, -5);
        assert!(close(camera.world_to_screen(world), anchor));
        // Back to step 0 is exactly 1:1.
        camera.zoom_at(anchor, 2);
        assert_eq!(camera.zoom(), 1.0);
        // Clamped.
        camera.zoom_at(anchor, 100);
        assert_eq!(camera.step(), MAX_ZOOM_STEP);
        camera.zoom_at(anchor, -100);
        assert_eq!(camera.step(), MIN_ZOOM_STEP);
        assert!(close(camera.world_to_screen(world), anchor));
    }

    #[test]
    fn fit() {
        let mut camera = Camera::default();
        // 255x255 tiles = 8160 px into 1000x800: 0.0980 fits, so step -7 (2^-3.5 = 0.088).
        camera.fit(Point::new(1000.0, 800.0), Coord3::new(255, 255, 1));
        assert_eq!(camera.step(), -7);
        let world = map_world_size(Coord3::new(255, 255, 1));
        let shown = camera.visible_world(Point::new(1000.0, 800.0));
        assert!(shown.min.x <= 0.0 && shown.min.y <= 0.0);
        assert!(shown.max.x >= world.x && shown.max.y >= world.y);
        // Centred.
        assert!(((shown.min.x + shown.max.x) / 2.0 - world.x / 2.0).abs() < 1e-2);
        assert!(((shown.min.y + shown.max.y) / 2.0 - world.y / 2.0).abs() < 1e-2);

        // A tiny map is limited by the largest zoom.
        camera.fit(Point::new(1000.0, 800.0), Coord3::new(1, 1, 1));
        assert_eq!(camera.step(), MAX_ZOOM_STEP);

        camera.center_on(Point::new(64.0, 64.0), Point::new(100.0, 100.0));
        assert!(close(
            camera.world_to_screen(Point::new(64.0, 64.0)),
            Point::new(50.0, 50.0)
        ));
    }
}
