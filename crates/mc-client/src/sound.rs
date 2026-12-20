//! Sound playback.
//!
//! Sounds are decoded from the player's own asset store (the `.ogg` files the
//! vanilla client ships), so no audio is bundled with this project. If no audio
//! device is available the engine disables itself and the game keeps running.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use mc_render::assets::Assets;
use rodio::Source;

pub struct SoundEngine {
    sink: Option<rodio::stream::MixerDeviceSink>,
    assets: Arc<Assets>,
    /// Decoded file bytes, keyed by resource path.
    cache: HashMap<String, Arc<[u8]>>,
    pub enabled: bool,
    pub master_volume: f32,
}

impl SoundEngine {
    pub fn new(assets: Arc<Assets>) -> Self {
        match rodio::DeviceSinkBuilder::open_default_sink() {
            Ok(sink) => {
                log::info!("audio device opened");
                Self {
                    sink: Some(sink),
                    assets,
                    cache: HashMap::new(),
                    enabled: true,
                    master_volume: 0.6,
                }
            }
            Err(err) => {
                log::warn!("no audio device ({err}); running silently");
                Self {
                    sink: None,
                    assets,
                    cache: HashMap::new(),
                    enabled: false,
                    master_volume: 0.0,
                }
            }
        }
    }

    /// Plays a sound effect by resource path, e.g. `minecraft/sounds/dig/stone1.ogg`.
    pub fn play(&mut self, path: &str, volume: f32) {
        let Some(sink) = self.sink.as_ref() else { return };
        let bytes = match self.cache.get(path) {
            Some(bytes) => bytes.clone(),
            None => match self.assets.read(path) {
                Some(raw) => {
                    let arc: Arc<[u8]> = Arc::from(raw.into_boxed_slice());
                    self.cache.insert(path.to_string(), arc.clone());
                    arc
                }
                None => {
                    log::debug!("sound not found: {path}");
                    return;
                }
            },
        };

        match rodio::Decoder::new(Cursor::new(bytes)) {
            Ok(decoder) => {
                let gain = (volume * self.master_volume).clamp(0.0, 1.0);
                sink.mixer().add(decoder.amplify(gain));
            }
            Err(err) => log::debug!("cannot decode {path}: {err}"),
        }
    }
}
