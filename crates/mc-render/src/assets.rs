//! Asset resolution.
//!
//! Textures are never shipped with this client: they are read at runtime from
//! the player's own Minecraft installation, and any Java resource pack (folder
//! or `.zip`) layered on top, exactly like the vanilla client does. That means
//! custom textures authored for 1.8 keep working unchanged.
//!
//! Lookup order is: each resource pack in priority order, then the vanilla
//! asset store addressed through the asset index.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use zip::ZipArchive;

/// A decoded RGBA image.
#[derive(Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Image {
    /// Java animated textures are vertical strips of equally sized frames.
    pub fn frame_count(&self) -> u32 {
        if self.height > self.width && self.height % self.width == 0 {
            self.height / self.width
        } else {
            1
        }
    }

    pub fn frame(&self, index: u32) -> &[u8] {
        let frame_len = (self.width * self.width * 4) as usize;
        let start = (index as usize * frame_len).min(self.pixels.len().saturating_sub(1));
        let end = (start + frame_len).min(self.pixels.len());
        &self.pixels[start..end]
    }
}

/// A zip archive opened on demand and kept open for the session.
struct ZipPack {
    path: PathBuf,
    archive: parking_lot::Mutex<Option<ZipArchive<File>>>,
}

impl ZipPack {
    fn new(path: PathBuf) -> Self {
        Self { path, archive: parking_lot::Mutex::new(None) }
    }

    fn read(&self, name: &str) -> Option<Vec<u8>> {
        let mut guard = self.archive.lock();
        if guard.is_none() {
            let file = File::open(&self.path).ok()?;
            *guard = Some(ZipArchive::new(file).ok()?);
        }
        let archive = guard.as_mut()?;
        let mut entry = archive.by_name(name).ok()?;
        let mut bytes = Vec::with_capacity(entry.size() as usize);
        entry.read_to_end(&mut bytes).ok()?;
        Some(bytes)
    }
}

enum Pack {
    Dir(PathBuf),
    Zip(ZipPack),
}

pub struct Assets {
    /// Vanilla store: `<root>/objects/<hh>/<hash>` addressed via the index.
    objects: PathBuf,
    index: HashMap<String, String>,
    packs: Vec<Pack>,
    /// Small cache: texture name -> decoded image (animations keep all frames).
    cache: parking_lot::Mutex<HashMap<String, Option<Image>>>,
}

impl Assets {
    /// Builds the resolver from a `.minecraft`-style directory.
    ///
    /// `extra_packs` are resource packs given on the command line; they take
    /// priority in the order given.
    pub fn new(minecraft_dir: &Path, extra_packs: &[PathBuf]) -> Self {
        let assets_root = find_assets_root(minecraft_dir);
        let objects = assets_root.join("objects");
        let index = load_index(&assets_root).unwrap_or_default();

        let mut packs = Vec::new();
        for pack in extra_packs {
            if pack.is_dir() {
                packs.push(Pack::Dir(pack.clone()));
            } else if pack.is_file() {
                packs.push(Pack::Zip(ZipPack::new(pack.clone())));
            } else {
                log::warn!("resource pack not found: {}", pack.display());
            }
        }
        // Packs dropped in `resourcepacks/` are picked up automatically.
        let auto = minecraft_dir.join("resourcepacks");
        if let Ok(entries) = std::fs::read_dir(&auto) {
            let mut list: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.extension().map(|e| {
                        let e = e.to_string_lossy().to_lowercase();
                        e == "zip"
                    })
                    .unwrap_or(false)
                        || p.is_dir()
                })
                .collect();
            list.sort();
            for path in list {
                if path.is_dir() {
                    packs.push(Pack::Dir(path));
                } else {
                    packs.push(Pack::Zip(ZipPack::new(path)));
                }
            }
        }

        // In 1.8 the block/entity textures live inside the client jar rather
        // than in the asset store, so the jar is the last-resort source.
        let pack_count = packs.len();
        if let Some(jar) = find_vanilla_jar(minecraft_dir) {
            log::info!("vanilla client jar: {}", jar.display());
            packs.push(Pack::Zip(ZipPack::new(jar)));
        } else {
            log::warn!(
                "no 1.8 client jar found next to {}; textures will only come from resource packs",
                minecraft_dir.display()
            );
        }

        log::info!(
            "assets: {} index entries, {} resource pack(s) over vanilla at {}",
            index.len(),
            pack_count,
            assets_root.display()
        );

        Self { objects, index, packs, cache: parking_lot::Mutex::new(HashMap::new()) }
    }

    /// Reads a raw asset by resource path, e.g. `minecraft/textures/blocks/stone.png`.
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        // 1. Resource packs (highest priority first). Modern packs root their
        //    files under `assets/`, very old ones drop the `minecraft/`
        //    namespace entirely; try both layouts.
        let legacy = path.strip_prefix("minecraft/").unwrap_or(path);
        for pack in &self.packs {
            for candidate in [format!("assets/{path}"), path.to_string(), legacy.to_string()] {
                if let Some(bytes) = read_from_pack(pack, &candidate) {
                    return Some(bytes);
                }
            }
        }

        // 2. Vanilla asset store.
        let hash = self.index.get(path)?;
        let file = self.objects.join(&hash[0..2]).join(hash);
        std::fs::read(file).ok()
    }

    /// Loads and decodes a block texture by short name (`stone`, `wool_colored_red`).
    pub fn texture(&self, name: &str) -> Option<Image> {
        if let Some(cached) = self.cache.lock().get(name) {
            return cached.clone();
        }
        let image = self.load_texture_uncached(name);
        self.cache.lock().insert(name.to_string(), image.clone());
        image
    }

    fn load_texture_uncached(&self, name: &str) -> Option<Image> {
        let candidates = [
            format!("minecraft/textures/blocks/{name}.png"),
            format!("minecraft/textures/items/{name}.png"),
            format!("minecraft/textures/{name}.png"),
        ];
        for path in candidates {
            if let Some(bytes) = self.read(&path) {
                match decode_png(&bytes) {
                    Ok(img) => return Some(img),
                    Err(e) => log::warn!("cannot decode {path}: {e}"),
                }
            }
        }
        None
    }

    /// The default font sheet (`assets/minecraft/textures/font/ascii.png`).
    pub fn font(&self) -> Option<Image> {
        let name = "font/ascii";
        if let Some(cached) = self.cache.lock().get(name) {
            return cached.clone();
        }
        let bytes = self.read("minecraft/textures/font/ascii.png")?;
        let image = decode_png(&bytes).ok();
        self.cache.lock().insert(name.to_string(), image.clone());
        image
    }

    /// Package names of the active resource packs, for the F3 overlay.
    pub fn pack_names(&self) -> Vec<String> {
        self.packs
            .iter()
            .map(|p| match p {
                Pack::Dir(d) => d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                Pack::Zip(z) => z
                    .path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            })
            .collect()
    }
}

fn find_assets_root(minecraft_dir: &Path) -> PathBuf {
    // `<dir>/assets` (modern layout) or the directory itself when it already
    // contains `indexes/` and `objects/`.
    if minecraft_dir.join("indexes").is_dir() {
        return minecraft_dir.to_path_buf();
    }
    minecraft_dir.join("assets")
}

fn load_index(assets_root: &Path) -> Option<HashMap<String, String>> {
    let indexes = assets_root.join("indexes");
    let preferred = ["1.8.json", "1.8.9.json", "legacy.json"];
    let mut files: Vec<PathBuf> = Vec::new();
    for name in preferred {
        let p = indexes.join(name);
        if p.is_file() {
            files.push(p);
        }
    }
    if files.is_empty() {
        files = std::fs::read_dir(&indexes)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "json").unwrap_or(false))
            .collect();
    }

    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
        let Some(objects) = json.get("objects").and_then(|v| v.as_object()) else { continue };
        let mut map = HashMap::with_capacity(objects.len());
        for (name, value) in objects {
            if let Some(hash) = value.get("hash").and_then(|v| v.as_str()) {
                map.insert(name.clone(), hash.to_string());
            }
        }
        if !map.is_empty() {
            return Some(map);
        }
    }
    None
}

fn read_from_pack(pack: &Pack, path: &str) -> Option<Vec<u8>> {
    match pack {
        Pack::Dir(dir) => std::fs::read(dir.join(path)).ok(),
        Pack::Zip(zip) => zip.read(path),
    }
}

pub fn decode_png_public(bytes: &[u8]) -> std::result::Result<Image, String> {
    decode_png(bytes)
}

fn decode_png(bytes: &[u8]) -> std::result::Result<Image, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    // Paletted skins (the villager, for one) and low-bit-depth greyscale have to
    // be expanded before the pixels can go to the GPU.
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    buf.truncate(info.buffer_size());

    let (width, height) = (info.width, info.height);
    let pixels = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((width * height * 4) as usize);
            for chunk in buf.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((width * height * 4) as usize);
            for chunk in buf.chunks_exact(2) {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((width * height * 4) as usize);
            for g in &buf {
                out.extend_from_slice(&[*g, *g, *g, 255]);
            }
            out
        }
        png::ColorType::Indexed => {
            return Err("indexed PNG (palette) survived the expansion".into());
        }
    };

    Ok(Image { width, height, pixels })
}

/// Finds the 1.8 client jar so textures inside it can be read.
///
/// Looks at `MC_JAR`, then `<minecraft>/versions/<name>/<name>.jar` for a
/// version whose name starts with `1.8`, preferring `1.8.9`.
pub fn find_vanilla_jar(minecraft_dir: &Path) -> Option<PathBuf> {
    if let Ok(path) = std::env::var("MC_JAR") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }

    // Accept either the `.minecraft` directory or its `assets` child.
    let base = if minecraft_dir.file_name().map(|n| n == "assets").unwrap_or(false) {
        minecraft_dir.parent()?.to_path_buf()
    } else {
        minecraft_dir.to_path_buf()
    };

    let versions = base.join("versions");
    let entries = std::fs::read_dir(&versions).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("1.8") {
                return None;
            }
            let jar = entry.path().join(format!("{name}.jar"));
            jar.is_file().then_some(jar)
        })
        .collect();

    candidates.sort_by_key(|path| {
        let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if name == "1.8.9" {
            0
        } else if name == "1.8.8" {
            1
        } else {
            2
        }
    });
    candidates.into_iter().next()
}
