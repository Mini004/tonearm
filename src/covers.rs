//! Cover pictures: downloaded once, kept on disk, and held on the graphics card while in use.

use crate::{Msg, Outbox, api};
use rust_glass::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};

/// Pictures kept on the graphics card.
const KEEP: usize = 500;

struct Slot {
    image: Option<ImageId>,
    /// Width by height.
    shape: f32,
    used: u64,
}

pub struct Covers {
    slots: HashMap<String, Slot>,
    ask: Sender<String>,
}

/// Decoded pixels: width, height, RGBA.
pub type Pixels = (u32, u32, Vec<u8>);

impl Covers {
    /// With `menu`, for the window above the tray icon.
    pub fn new(dir: PathBuf, out: Outbox, menu: bool) -> Covers {
        let (ask, rx) = channel::<String>();
        let rx = Arc::new(Mutex::new(rx));
        let http = api::agent();
        for _ in 0..4 {
            let (rx, out, dir, http) = (rx.clone(), out.clone(), dir.clone(), http.clone());
            std::thread::spawn(move || {
                while let Some(key) = api::next(&rx) {
                    let pixels = load(&key, &dir, &http);
                    out.send(Msg::Image { menu, key, pixels });
                }
            });
        }
        Covers { slots: HashMap::new(), ask }
    }

    /// The picture for `key`: an address, a file, or `blur:STRENGTH:ADDRESS`. `None` until loaded.
    pub fn get(&mut self, key: &str, frame: u64) -> Option<ImageId> {
        if let Some(s) = self.slots.get_mut(key) {
            s.used = frame;
            return s.image;
        }
        self.slots.insert(key.into(), Slot { image: None, shape: 1.0, used: frame });
        let _ = self.ask.send(key.into());
        None
    }

    /// The middle of this picture that fills a place of the shape `place`.
    pub fn middle(&self, key: &str, place: f32) -> Rect {
        let part = self.slots.get(key).map_or(1.0, |s| s.shape) / place;
        let (w, h) = (1f32.min(1.0 / part), 1f32.min(part));
        rect((1.0 - w) * 0.5, (1.0 - h) * 0.5, w, h)
    }

    pub fn loaded(&mut self, ctx: &mut Context, key: String, pixels: Option<Pixels>) {
        let Some((w, h, rgba)) = pixels else { return };
        let image = ctx.add_image(w, h, rgba);
        let used = ctx.frame;
        if let Some(old) = self.slots.insert(key, Slot { image: Some(image), shape: w as f32 / h.max(1) as f32, used }).and_then(|s| s.image) {
            ctx.remove_image(old);
        }
        if self.slots.len() > KEEP {
            let mut ages: Vec<u64> = self.slots.values().map(|s| s.used).collect();
            ages.sort_unstable();
            let limit = ages[ages.len() - KEEP * 3 / 4].min(ctx.frame.saturating_sub(5));
            self.slots.retain(|_, s| {
                let keep = s.used >= limit;
                if !keep && let Some(i) = s.image {
                    ctx.remove_image(i);
                }
                keep
            });
        }
    }
}

fn load(key: &str, dir: &Path, http: &ureq::Agent) -> Option<Pixels> {
    let (blur, address) = match key.strip_prefix("blur:").and_then(|k| k.split_once(':')) {
        Some((strength, address)) => (strength.parse::<f32>().ok()?, address),
        None => (0.0, key),
    };
    let bytes = if address.starts_with("http") {
        let name: String = Sha256::digest(address).iter().take(16).map(|b| format!("{b:02x}")).collect();
        let file = dir.join(name);
        match std::fs::read(&file) {
            Ok(b) => b,
            Err(_) => {
                let mut answer = http.get(address).call().ok().filter(|a| a.status().is_success())?;
                let bytes = answer.body_mut().with_config().limit(20_000_000).read_to_vec().ok()?;
                let _ = std::fs::create_dir_all(dir);
                let part = dir.join(format!("{:?}.part", std::thread::current().id()));
                let _ = std::fs::write(&part, &bytes).and_then(|()| std::fs::rename(part, file));
                bytes
            }
        }
    } else {
        std::fs::read(address).ok()?
    };
    let mut img = image::load_from_memory(&bytes).ok()?;
    if blur > 0.0 {
        // Blurring a small copy is quick, and enlarging it smooths it further.
        let small = img.resize(160, 160, image::imageops::FilterType::Triangle).blur(blur * 14.0);
        img = small.resize(640, 640, image::imageops::FilterType::CatmullRom);
    } else if img.width().max(img.height()) > 2560 {
        img = img.resize(2560, 2560, image::imageops::FilterType::Triangle);
    }
    let img = img.into_rgba8();
    Some((img.width(), img.height(), img.into_raw()))
}

/// Deletes the oldest pictures on disk once there are more than `most`.
pub fn tidy(dir: &Path, most: usize) {
    let Ok(files) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = files.flatten().filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).collect();
    files.sort();
    let extra = files.len().saturating_sub(most);
    for (_, path) in files.into_iter().take(extra) {
        let _ = std::fs::remove_file(path);
    }
}
