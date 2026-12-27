#![windows_subsystem = "windows"]
//! Tonearm, a small Spotify player that looks the way you want.

mod announce;
mod api;
mod app;
mod cloud;
mod covers;
mod deck;
mod demo;
mod keys;
mod liked;
mod lyrics;
mod menu;
mod mixed;
mod model;
mod options;
mod pages;
mod parts;
mod player;
mod popout;
mod searches;
mod secret;
mod settings;
mod tray;
mod tube;
mod update;
mod view;

use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};

/// What the worker threads tell the window.
#[derive(Debug)]
pub enum Msg {
    /// Open this address in the browser.
    Open(String),
    Login(Result<(), String>),
    LoggedOut,
    Me(Result<model::Card, api::Fail>),
    List { key: String, first: bool, result: Result<api::Batch, api::Fail> },
    /// The addresses asked about, and the ones answered with "is in the library".
    Saved(Vec<String>, Vec<(String, bool)>),
    /// A song of a list from several sites may be over.
    Turn,
    /// This list is no longer up to date.
    Changed(String),
    Toast(String),
    Error(String),
    Phase(player::Phase),
    Now(Box<player::Now>),
    /// A cover is there, or could not be loaded. With `menu`, for the window above the tray icon.
    Image { menu: bool, key: String, pixels: Option<covers::Pixels> },
    /// The lyrics of the song with this address.
    Lyrics(String, lyrics::Lyrics),
    /// The page with the player of another site.
    Site(deck::Site, deck::Word),
    /// The name and picture of a list on SoundCloud.
    Head(model::Card),
    /// Go to this address of ours.
    Go(String),
    /// How the login to Google went.
    Google(Result<(), String>),
    /// The video should go there.
    Video(deck::Place),
    /// The video's own window has another size.
    VideoSized,
    /// `settings.toml` was written at this time.
    SettingsFile(Option<std::time::SystemTime>),
    /// A media key of the keyboard.
    MediaKey(player::Cmd),
    Tray(tray::Click),
    Update(update::News),
    /// A sleep timer has run out, perhaps one that no longer counts.
    Sleep,
}

/// Sends messages to the window and wakes it up.
#[derive(Clone)]
pub struct Outbox {
    tx: Sender<Msg>,
    waker: Arc<OnceLock<rust_glass::Waker>>,
}

impl Outbox {
    pub fn send(&self, m: Msg) {
        if self.tx.send(m).is_ok() && let Some(w) = self.waker.get() {
            w.wake();
        }
    }
}

/// Everything the app keeps is in the folder `data` beside the program.
fn data_folder(demo: bool) -> std::path::PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name(if demo { "demo-data" } else { "data" })
}

fn main() {
    let has = |name: &str| std::env::args().any(|a| a == name);
    let demo = has("--demo");
    let dir = data_folder(demo);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return complain(&format!("Tonearm cannot write to {}: {e}", dir.display()));
    }
    // Two at once would fight over the settings and the player.
    let lock = || std::fs::File::create(dir.join("running")).and_then(|f| f.try_lock().map(|()| f).map_err(std::io::Error::other)).ok();
    // After a restart the old one may take a moment to end.
    let tries = if has("--restart") { 100 } else { 1 };
    let held = (0..tries).find_map(|i| {
        std::thread::sleep(std::time::Duration::from_millis(if i > 0 { 100 } else { 0 }));
        lock()
    });
    let Some(_held) = held else {
        if !tray::open_running(&dir) {
            complain("Tonearm is already open.");
        }
        return;
    };
    let fake = demo.then(demo::start);
    if fake.is_some() {
        let _ = secret::save(&dir, &secret::Login { client_id: "demo".into(), refresh_token: "demo".into() });
    }
    let mut app = app::Tonearm::new(dir, fake);
    app.resume = has("--resume");
    app.look_after_updates();
    keys::start(app.outbox(), app.settings.playback.media_keys);
    let options = rust_glass::Options {
        title: "Tonearm".into(),
        size: (1180.0, 760.0),
        min_size: (760.0, 520.0),
        icon: icon(),
        visible: !has("--tray"),
        ..Default::default()
    };
    if let Err(e) = rust_glass::run(options, app) {
        complain(&format!("The window could not be opened: {e}"));
    }
}

/// The app has no console, so problems before the window exists go into a message box.
fn complain(text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MessageBoxW};
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // SAFETY: both texts end with a zero and live through the call.
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(text).as_ptr(), wide("Tonearm").as_ptr(), MB_ICONWARNING) };
}

fn icon() -> Option<rust_glass::WindowIcon> {
    let i = image::load_from_memory(include_bytes!("../assets/icon.png")).ok()?.to_rgba8();
    Some(rust_glass::WindowIcon { width: i.width(), height: i.height(), rgba: i.into_raw() })
}

#[cfg(test)]
mod tests;
