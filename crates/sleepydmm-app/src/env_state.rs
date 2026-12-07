//! A loaded environment plus what drawing it needs: the look cache and its atlas textures.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, TextureHandle, TextureId, TextureOptions,
};
use sleepydmm_core::env::{AccessIds, CodebaseConfig, Environment, Orient};
use sleepydmm_core::map::Prefab;
use sleepydmm_core::orient::Reorienter;
use sleepydmm_core::tile_edit::TileDefaults;
use sleepydmm_core::view::{Look, LookCache};

/// Atlas page size in pixels; 4096 is safe on any GPU egui runs on.
pub const ATLAS_PAGE: u32 = 4096;

pub struct EnvState {
    /// Unique to each environment loaded, so views know when theirs was replaced.
    pub id: u64,
    pub env: Environment,
    pub config: Option<CodebaseConfig>,
    /// The access datums, if the config says how to find them.
    pub access: AccessIds,
    pub looks: LookCache,
    /// The turf and area a tile gets when its own are deleted.
    pub defaults: TileDefaults,
    /// One texture per atlas page.
    textures: Vec<TextureHandle>,
    /// `.dmm` files under the environment's folder, found when first asked for.
    available_maps: Option<Vec<PathBuf>>,
}

impl EnvState {
    /// `smooth`: draw atoms as in game, as the config says: smoothed, and doors painted.
    pub fn new(env: Environment, smooth: bool) -> EnvState {
        let config = CodebaseConfig::for_dme(env.dme());
        let mut looks = LookCache::new(&env, ATLAS_PAGE);
        let smoothing = config.as_ref().and_then(|config| config.smoothing.clone());
        looks.set_smoothing(smoothing, smooth);
        looks.set_door_paint(config.as_ref().and_then(|config| config.door_paint.clone()));
        looks.set_pixel_offsets(
            config
                .as_ref()
                .map_or_else(Vec::new, |config| config.pixel_offsets.clone()),
        );
        let defaults = TileDefaults::from_env(&env);
        let access = (config.as_ref().and_then(|config| config.access.as_ref()))
            .map(|access| AccessIds::load(&env, access))
            .unwrap_or_default();
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        EnvState {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            env,
            config,
            access,
            looks,
            defaults,
            textures: Vec::new(),
            available_maps: None,
        }
    }

    /// Uploads the atlas pages that changed since the last call: new pages whole, others just the
    /// changed region. Call after using `looks` and before using textures.
    pub fn sync_textures(&mut self, ctx: &egui::Context) {
        let size = ATLAS_PAGE as usize;
        for (page, region) in self.looks.take_dirty() {
            let pixels = self.looks.sprites().atlas().pages()[page].pixels();
            if page >= self.textures.len() {
                let image = ColorImage::from_rgba_unmultiplied([size, size], pixels);
                let name = format!("atlas-{page}");
                self.textures
                    .push(ctx.load_texture(name, image, TextureOptions::NEAREST));
                continue;
            }
            let (x, y) = (region.x as usize, region.y as usize);
            let (w, h) = (region.width as usize, region.height as usize);
            let mut rgba = Vec::with_capacity(w * h * 4);
            for row in y..y + h {
                let start = (row * size + x) * 4;
                rgba.extend_from_slice(&pixels[start..start + w * 4]);
            }
            let image = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
            self.textures[page].set_partial([x, y], image, TextureOptions::NEAREST);
        }
    }

    /// What turns atoms when the map is rotated or flipped, by the config's rules (dirs and
    /// offsets alone without a config).
    pub fn reorienter(&mut self) -> Reorienter<'_> {
        static NO_RULES: Orient = Orient {
            cables: Vec::new(),
            mirror_pairs: Vec::new(),
            mirror_dirs: Vec::new(),
            tile_count_vars: Vec::new(),
        };
        let (rules, offsets) = match &self.config {
            Some(config) => (&config.orient, &config.pixel_offsets[..]),
            None => (&NO_RULES, &[][..]),
        };
        Reorienter::new(&self.env, rules, offsets, self.looks.sprites_mut().icons())
    }

    /// The texture of an atlas page. The page must have been synced.
    pub fn texture(&self, page: usize) -> TextureId {
        self.textures[page].id()
    }

    /// An image of a type's default look, `size` points square, or `None` if it has no icon.
    pub fn type_icon(
        &mut self,
        ctx: &egui::Context,
        path: &str,
        size: f32,
    ) -> Option<egui::Image<'static>> {
        let look = self.looks.type_look(&self.env, path);
        self.icon_of(ctx, look, size)
    }

    /// An image of a look, `size` points square, or `None` if it draws nothing.
    /// How many dirs (1, 4 or 8) the icon state `prefab` shows has; 1 if it has no icon.
    pub fn dir_count(&mut self, prefab: &Prefab) -> u32 {
        let vars = self.env.render_vars(prefab);
        let icons = self.looks.sprites_mut().icons();
        vars.icon
            .as_deref()
            .and_then(|icon| icons.state_dirs(icon, &vars.icon_state))
            .unwrap_or(1)
    }

    pub fn icon_of(
        &mut self,
        ctx: &egui::Context,
        look: Look,
        size: f32,
    ) -> Option<egui::Image<'static>> {
        let slot = look.slot?;
        self.sync_textures(ctx);
        let [u0, v0, u1, v1] = look.uv;
        let [r, g, b, a] = look.color;
        Some(
            egui::Image::new((self.texture(slot.page), egui::vec2(size, size)))
                .uv(Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)))
                .tint(Color32::from_rgba_unmultiplied(r, g, b, a))
                .fit_to_exact_size(egui::vec2(size, size)),
        )
    }

    /// Every `.dmm` under the environment's folder, sorted, relative paths first-found.
    pub fn available_maps(&mut self) -> &[PathBuf] {
        let root = self.env.root_dir().to_owned();
        self.available_maps.get_or_insert_with(|| {
            let mut found = Vec::new();
            find_maps(&root, &mut found);
            found.sort();
            found
        })
    }

    pub fn name(&self) -> String {
        match &self.config {
            Some(config) => config.name.clone(),
            None => file_name(self.env.dme()),
        }
    }
}

/// Collects `.dmm` files under `dir`, skipping hidden folders (such as `.git`) and
/// `node_modules`.
fn find_maps(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if !name.starts_with('.') && name != "node_modules" {
                find_maps(&path, found);
            }
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dmm"))
        {
            found.push(path);
        }
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
