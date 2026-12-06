//! How each distinct prefab is drawn, worked out once per environment and shared by every map.

use std::collections::HashMap;

use sleepydmm_env::{
    AtlasSlot, DIR_NAMES, DoorPaint, DrawOrder, Environment, Layer, PixelOffsets, Region,
    Smoothing, SpriteAtlas, is_subpath,
};
use sleepydmm_map::{Constant, Coord3, GridMap, Prefab};

use super::door_paint::Painter;
use super::smoothing::{Smoothed, Smoother};

/// How one prefab is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub order: DrawOrder,
    /// The sprite (or placeholder) in the atlas; `None` draws nothing.
    pub slot: Option<AtlasSlot>,
    /// Texture coordinates of `slot`: `[min_x, min_y, max_x, max_y]`.
    pub uv: [f32; 4],
    /// Offset in pixels: x to the right, y upwards (as `pixel_y`).
    pub offset: [i32; 2],
    /// Multiplied into the sprite, unpremultiplied RGBA.
    pub color: [u8; 4],
}

/// The sprite atlas of an environment plus the look of every prefab drawn so far.
pub struct LookCache {
    sprites: SpriteAtlas,
    page_size: u32,
    /// Keyed by the prefab's text form, since `Prefab` isn't `Hash`.
    looks: HashMap<String, Look>,
    smoother: Smoother,
    painter: Painter,
    pixel_offsets: Vec<PixelOffsets>,
    /// Which `pixel_offsets` rule a type (by path) falls under.
    offset_rule: HashMap<String, Option<usize>>,
    /// Atoms are drawn as in game: smoothed and painted ([`LookCache::look_at`]).
    smooth: bool,
    /// Looks of smoothed and painted atoms, by prefab and the frames they are made of.
    smoothed: HashMap<(String, Vec<Layer>), Look>,
    /// Changes whenever looks on the map may have changed without the map changing.
    generation: u64,
}

impl LookCache {
    /// See [`SpriteAtlas::new`] for `page_size`. Nothing is smoothed until
    /// [`set_smoothing`](Self::set_smoothing) says how.
    pub fn new(env: &Environment, page_size: u32) -> LookCache {
        LookCache {
            sprites: SpriteAtlas::new(env.root_dir(), page_size),
            page_size,
            looks: HashMap::new(),
            smoother: Smoother::default(),
            painter: Painter::default(),
            pixel_offsets: Vec::new(),
            offset_rule: HashMap::new(),
            smooth: false,
            smoothed: HashMap::new(),
            generation: 0,
        }
    }

    /// Smooths as the codebase config's `smoothing` says (`None`: nothing is smoothed), if
    /// `smooth` is on.
    pub fn set_smoothing(&mut self, rules: Option<Smoothing>, smooth: bool) {
        self.smoother = Smoother::new(rules);
        self.smoothed.clear();
        self.smooth = smooth;
        self.generation += 1;
    }

    /// Paints doors as the codebase config's `door_paint` says (`None`: none are), when
    /// smoothing is on.
    pub fn set_door_paint(&mut self, rules: Option<DoorPaint>) {
        self.painter = Painter::new(rules);
        self.smoothed.clear();
        self.generation += 1;
    }

    /// Offsets atoms by their dir as the codebase config's `pixel_offsets` says, when smoothing
    /// is on.
    pub fn set_pixel_offsets(&mut self, rules: Vec<PixelOffsets>) {
        self.pixel_offsets = rules;
        self.offset_rule.clear();
        self.generation += 1;
    }

    /// Turns smoothing (and painting) on or off.
    pub fn set_smooth(&mut self, smooth: bool) {
        if smooth != self.smooth {
            self.smooth = smooth;
            self.generation += 1;
        }
    }

    pub fn smooth(&self) -> bool {
        self.smooth
    }

    /// Changes whenever atoms on a map may look different without the map changing (smoothing
    /// turned on or off), so views know to draw them again.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn page_size(&self) -> u32 {
        self.page_size
    }

    pub fn sprites(&self) -> &SpriteAtlas {
        &self.sprites
    }

    pub fn sprites_mut(&mut self) -> &mut SpriteAtlas {
        &mut self.sprites
    }

    /// Atlas pages changed since the last call, for the UI to upload.
    pub fn take_dirty(&mut self) -> Vec<(usize, Region)> {
        self.sprites.take_dirty()
    }

    /// How a prefab looks, packing its sprite into the atlas if it is new.
    pub fn look(&mut self, env: &Environment, prefab: &Prefab) -> Look {
        let key = prefab.to_string();
        if let Some(&look) = self.looks.get(&key) {
            return look;
        }
        let vars = env.render_vars(prefab);
        let slot = self.sprites.slot(&vars).slot();
        let look = Look {
            order: vars.draw_order(&prefab.path),
            slot,
            uv: slot.map_or([0.0; 4], |slot| slot.uv(self.page_size)),
            offset: [vars.offset_x, vars.offset_y],
            color: vars.color,
        };
        self.looks.insert(key, look);
        look
    }

    /// How a prefab on `coord` of `map` looks: if smoothing is on, smoothed with its neighbours
    /// if it smooths, or painted if it is a door, and offset by its dir if the config says so;
    /// otherwise as [`look`](Self::look).
    pub fn look_at(
        &mut self,
        env: &Environment,
        map: &GridMap,
        coord: Coord3,
        prefab: &Prefab,
    ) -> Look {
        if !self.smooth {
            return self.look(env, prefab);
        }
        let mut look = self.drawn_at(env, map, coord, prefab);
        if let Some(offset) = self.pixel_offset(env, prefab) {
            look.offset = offset;
        }
        look
    }

    /// The offset `pixel_offsets` gives an atom by its dir, if any.
    fn pixel_offset(&mut self, env: &Environment, prefab: &Prefab) -> Option<[i32; 2]> {
        if self.pixel_offsets.is_empty() {
            return None;
        }
        let rule = match self.offset_rule.get(&prefab.path) {
            Some(&rule) => rule,
            None => {
                let rule = self
                    .pixel_offsets
                    .iter()
                    .enumerate()
                    .filter_map(|(index, rule)| {
                        let base = rule.types.iter().filter(|b| is_subpath(&prefab.path, b));
                        Some((base.map(String::len).max()?, index))
                    })
                    .max_by_key(|&(length, _)| length)
                    .map(|(_, index)| index);
                self.offset_rule.insert(prefab.path.clone(), rule);
                rule
            }
        }?;
        let dir = env.render_vars(prefab).dir;
        let (name, _) = DIR_NAMES.iter().find(|&&(_, d)| d == dir)?;
        self.pixel_offsets[rule].offsets.get(*name).copied()
    }

    /// [`look_at`](Self::look_at) but for the offset.
    fn drawn_at(
        &mut self,
        env: &Environment,
        map: &GridMap,
        coord: Coord3,
        prefab: &Prefab,
    ) -> Look {
        let icons = self.sprites.icons();
        let smoothed = match self.smoother.smoothed(env, icons, map, coord, prefab) {
            Some(smoothed) => smoothed,
            None => match self.painter.painted(env, icons, map, coord, prefab) {
                Some(layers) => Smoothed {
                    layers,
                    material_color: None,
                    spawner_order: None,
                    plain: false,
                },
                None => return self.look(env, prefab),
            },
        };
        let key = (prefab.to_string(), smoothed.layers);
        if let Some(&look) = self.smoothed.get(&key) {
            return look;
        }
        let mut look = self.look(env, prefab);
        if let Some(slot) = self.sprites.composite(&key.1) {
            look.slot = Some(slot);
            look.uv = slot.uv(self.page_size);
            if let Some(path) = &smoothed.spawner_order {
                look.order = self.look(env, &Prefab::from_path(path)).order;
            }
            if smoothed.plain {
                look.color = [255; 4];
            } else {
                let own_color = matches!(
                    env.instance_var(prefab, "color").constant(),
                    Some(Constant::String(_))
                );
                if let (false, Some([r, g, b])) = (own_color, smoothed.material_color) {
                    look.color = [r, g, b, look.color[3]];
                }
            }
        }
        self.smoothed.insert(key, look);
        look
    }

    /// How a type looks with its default vars (for the environment tree).
    pub fn type_look(&mut self, env: &Environment, path: &str) -> Look {
        self.look(env, &Prefab::from_path(path))
    }

    /// Number of distinct prefabs looked up so far.
    pub fn len(&self) -> usize {
        self.looks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.looks.is_empty()
    }
}
