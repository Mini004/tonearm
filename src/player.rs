//! Playback. The sound comes from Spotify Soloist, Spotify's own player without a window. This
//! module installs it, starts it, and talks to it over its local WebSocket.

use crate::announce::{Announcement, lan_port};
use crate::model::{Link, Track, is_talk, list, text};
use crate::{Msg, Outbox};
use serde_json::{Value, json};
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::{Error as WsError, Message};

const DOWNLOAD: &str = "https://soloist-builds.spotifycdn.com/soloist_release_windows_x86_64.zip";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// What the player ends with when its build is older than 90 days.
const EXPIRED: i32 = 10;

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// Go on, or play this address.
    Play(Option<String>),
    Pause,
    Next,
    Previous,
    Seek(u32),
    Volume(u8),
    Shuffle(bool),
    Repeat(Repeat),
    Queue(String),
    /// Download the player from Spotify. The user has agreed to Spotify's terms.
    Install,
    /// Hand the user's Soloist key to the player, which keeps it.
    Key(String),
    /// Start again with other options.
    Restart(Config),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    List,
    Song,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub device: String,
    pub volume: u8,
    pub loudness: String,
    pub exclusive: bool,
}

/// How far the player has come.
#[derive(Clone, Debug, PartialEq)]
pub enum Phase {
    Missing,
    /// Share of the download done.
    Installing(f32),
    /// With the reason, if the old key was refused.
    NeedsKey(String),
    Starting,
    Running,
    /// The build is too old for Spotify.
    Expired,
    Failed(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Idle,
    Playing,
    Paused,
    Buffering,
}

/// What is playing.
#[derive(Clone, Debug)]
pub struct Now {
    /// The user has picked this player in a Spotify app at least once.
    pub paired: bool,
    /// Spotify plays here and not on another device.
    pub active: bool,
    pub status: Status,
    pub track: Option<Track>,
    pub context: Link,
    position: f64,
    speed: f64,
    at: Instant,
    pub volume: u8,
    pub shuffle: bool,
    pub repeat: Repeat,
    pub quality: String,
    pub upcoming: Vec<Track>,
}

impl Default for Now {
    fn default() -> Self {
        Now {
            paired: false,
            active: false,
            status: Status::Idle,
            track: None,
            context: Link::default(),
            position: 0.0,
            speed: 0.0,
            at: Instant::now(),
            volume: 30,
            shuffle: false,
            repeat: Repeat::Off,
            quality: String::new(),
            upcoming: Vec::new(),
        }
    }
}

impl Now {
    pub fn playing(&self) -> bool {
        matches!(self.status, Status::Playing | Status::Buffering)
    }

    pub fn position_ms(&self) -> u32 {
        let p = self.position + self.speed * self.at.elapsed().as_secs_f64() * 1000.0;
        let end = self.track.as_ref().map_or(u32::MAX, |t| if t.ms == 0 { u32::MAX } else { t.ms });
        p.clamp(0.0, end as f64) as u32
    }

    /// How many songs to skip until the DJ talks and brings something else.
    pub fn until_talk(&self) -> usize {
        self.upcoming.iter().position(|t| is_talk(&t.uri)).map_or(self.upcoming.len(), |i| i + 1).max(1)
    }

    /// Shows a jump at once, before the player confirms it.
    pub fn seek(&mut self, ms: u32) {
        (self.position, self.at) = (ms as f64, Instant::now());
    }

    /// For a player that is not Spotify's.
    pub fn tell(&mut self, playing: bool, ms: u32) {
        self.status = if playing { Status::Playing } else { Status::Paused };
        self.speed = if playing { 1.0 } else { 0.0 };
        self.seek(ms);
    }

    fn status(&mut self, s: &str) {
        self.status = match s {
            "playing" => Status::Playing,
            "paused" => Status::Paused,
            "buffering" => Status::Buffering,
            _ => Status::Idle,
        };
    }

    fn place(&mut self, p: &Value) {
        let Some(ms) = p["position_ms"].as_f64() else { return };
        self.speed = p["speed"].as_f64().unwrap_or(0.0).clamp(0.0, 4.0);
        self.position = ms;
        self.at = Instant::now();
        // The report may be a little old.
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0);
        let age = now - p["timestamp_ms"].as_f64().unwrap_or(now);
        if (0.0..3_600_000.0).contains(&age) {
            self.position += age * self.speed;
        }
    }

    fn options(&mut self, o: &Value) {
        self.shuffle = o["shuffle"] == true;
        self.repeat = match text(o, "/repeat") {
            "context" => Repeat::List,
            "track" => Repeat::Song,
            _ => Repeat::Off,
        };
    }

    /// Takes in one message of the player. Returns an error it reports.
    pub fn apply(&mut self, v: &Value) -> Option<String> {
        let link = |e: &Value| Link { name: text(e, "/decorations/identity/name").into(), uri: text(e, "/uri").into() };
        match text(v, "/type") {
            "auth_state" => {
                self.paired = v["logged_in"] == true;
                self.active = v["is_active"] == true;
            }
            "device_changed" => self.active = v["is_active"] == true,
            "playback_state" => {
                self.status(text(v, "/status"));
                self.track = Track::entity(&v["item"]);
                self.context = link(&v["context"]);
                self.place(&v["position"]);
                self.options(&v["options"]);
                self.volume = v["volume"].as_f64().unwrap_or(self.volume as f64).clamp(0.0, 100.0) as u8;
                self.active = v["is_active"] == true;
                self.quality = quality(&v["audio_quality"]);
            }
            "track_changed" => {
                let new = Track::entity(&v["item"]);
                // The position comes a moment later.
                if new.as_ref().map(|t| &t.uri) != self.track.as_ref().map(|t| &t.uri) {
                    self.seek(0);
                }
                self.track = new;
            }
            "playback_changed" => {
                self.seek(self.position_ms());
                self.status(text(v, "/status"));
                self.speed = if self.status == Status::Playing { 1.0 } else { 0.0 };
            }
            "volume_changed" => self.volume = v["volume"].as_f64().unwrap_or(0.0).clamp(0.0, 100.0) as u8,
            "context_changed" => self.context = link(&v["context"]),
            "options_changed" => self.options(&v["options"]),
            "position_sync" => self.place(&v["position"]),
            "queue_changed" => self.upcoming = list(v, "/upcoming").iter().filter_map(|e| Track::entity(&e["item"])).collect(),
            "error" => return Some(text(v, "/message").to_owned()),
            _ => {}
        }
        None
    }
}

fn quality(q: &Value) -> String {
    let name = match text(q, "/tier") {
        "low" => "Low",
        "normal" => "Normal",
        "high" => "High",
        "very_high" => "Very high",
        "lossless" => "Lossless",
        _ => return String::new(),
    };
    match q["source_bit_depth"].as_u64() {
        Some(bits) => format!("{name} {bits}-bit"),
        None => name.into(),
    }
}

/// The messages for a command, in the order the player wants them.
fn messages(cmd: &Cmd, active: bool) -> Vec<Value> {
    let one = |v: Value| vec![v];
    let set = |command: &str, on: bool| json!({"type": "command", "command": command, "enabled": on});
    let plain = |command: &str| json!({"type": "command", "command": command});
    match cmd {
        Cmd::Play(Some(uri)) => one(json!({"type": "command", "command": "play", "uri": uri})),
        Cmd::Play(None) if active => one(plain("play")),
        Cmd::Play(None) => vec![plain("activate"), plain("play")],
        Cmd::Pause => one(plain("pause")),
        Cmd::Next => one(plain("skip_next")),
        Cmd::Previous => one(plain("skip_prev")),
        Cmd::Seek(ms) => one(json!({"type": "command", "command": "seek", "position_ms": ms})),
        Cmd::Volume(v) => one(json!({"type": "command", "command": "set_volume", "volume": v.min(&100)})),
        Cmd::Shuffle(on) => one(set("set_shuffle", *on)),
        Cmd::Repeat(Repeat::Off) => vec![set("set_repeat_track", false), set("set_repeat_context", false)],
        Cmd::Repeat(Repeat::List) => vec![set("set_repeat_track", false), set("set_repeat_context", true)],
        Cmd::Repeat(Repeat::Song) => vec![set("set_repeat_context", false), set("set_repeat_track", true)],
        Cmd::Queue(uri) => one(json!({"type": "command", "command": "add_to_queue", "uri": uri})),
        Cmd::Install | Cmd::Key(_) | Cmd::Restart(_) => vec![],
    }
}

/// Ends the player together with this app, also when the app crashes.
struct Leash(windows_sys::Win32::Foundation::HANDLE);

// SAFETY: a job handle may be used from any thread.
unsafe impl Send for Leash {}

impl Leash {
    fn new() -> Leash {
        use windows_sys::Win32::System::JobObjects::*;
        // SAFETY: plain calls with a struct of the size given.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of_val(&info) as u32;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const info).cast(), size);
            Leash(job)
        }
    }

    fn hold(&self, child: &Child) {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: both handles are open.
        unsafe { windows_sys::Win32::System::JobObjects::AssignProcessToJobObject(self.0, child.as_raw_handle()) };
    }
}

struct Player {
    dir: PathBuf,
    config: Config,
    rx: Receiver<Cmd>,
    out: Outbox,
    leash: Leash,
}

/// Why a session with the player ended.
enum End {
    /// The app is closing.
    Quit,
    Again,
    Install,
    Lost,
}

/// Starts the thread that looks after the player. With `fake`, it only connects to that port.
pub fn start(dir: PathBuf, config: Config, fake: Option<u16>, out: Outbox) -> Sender<Cmd> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut p = Player { dir, config, rx, out, leash: Leash::new() };
        match fake {
            Some(port) => {
                p.talk(port, None);
            }
            None => p.live(),
        }
    });
    tx
}

/// `soloist.exe`, directly in the folder or one level down.
fn find_exe(app: &Path) -> Option<PathBuf> {
    let here = app.join("soloist.exe");
    if here.is_file() {
        return Some(here);
    }
    std::fs::read_dir(app).ok()?.flatten().map(|e| e.path().join("soloist.exe")).find(|p| p.is_file())
}

pub fn good_key(key: &str) -> bool {
    (1..=4096).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_graphic())
}

impl Player {
    fn phase(&self, p: Phase) {
        self.out.send(Msg::Phase(p));
    }

    fn state(&self) -> PathBuf {
        self.dir.join("state")
    }

    fn exe(&self) -> Option<PathBuf> {
        find_exe(&self.dir.join("app"))
    }

    fn live(&mut self) {
        let mut failures = 0;
        loop {
            // The old one has ended by now, so a downloaded update can take its place.
            if let Err(e) = swap(&self.dir) {
                self.out.send(Msg::Error(format!("The player's update has to wait: {e}")));
            }
            let Some(exe) = self.exe() else {
                self.phase(Phase::Missing);
                if !self.wait_for_user() {
                    return;
                }
                continue;
            };
            if !self.dir.join("key-saved").exists() {
                self.phase(Phase::NeedsKey(String::new()));
                if !self.wait_for_user() {
                    return;
                }
                continue;
            }
            self.phase(Phase::Starting);
            let begin = Instant::now();
            let mut child = match self.launch(&exe) {
                Ok(c) => c,
                Err(e) => {
                    self.phase(Phase::Failed(format!("The player could not be started: {e}")));
                    if !self.wait_for_user() {
                        return;
                    }
                    continue;
                }
            };
            let end = match self.wait_for_port(&mut child) {
                Some(port) => self.talk(port, Some(&mut child)),
                None => End::Lost,
            };
            // Give it a moment to end by itself, its exit code tells why.
            let code = (0..10).find_map(|_| {
                std::thread::sleep(Duration::from_millis(100));
                child.try_wait().ok().flatten()
            });
            let _ = child.kill();
            let _ = child.wait();
            match end {
                End::Quit => return,
                End::Again => failures = 0,
                End::Install => self.install(),
                End::Lost => {
                    let reason = self.last_words();
                    if code.and_then(|c| c.code()) == Some(EXPIRED) {
                        self.phase(Phase::Expired);
                    } else if reason.to_lowercase().contains("api key") {
                        let _ = std::fs::remove_file(self.dir.join("key-saved"));
                        self.phase(Phase::NeedsKey(reason));
                    } else {
                        failures = if begin.elapsed() > Duration::from_secs(60) { 1 } else { failures + 1 };
                        if failures < 4 {
                            std::thread::sleep(Duration::from_secs(failures));
                            continue;
                        }
                        failures = 0;
                        self.phase(Phase::Failed(format!("The player keeps stopping. {reason}")));
                    }
                    if !self.wait_for_user() {
                        return;
                    }
                }
            }
        }
    }

    /// Waits until the user does something about a problem. `false` when the app is closing.
    fn wait_for_user(&mut self) -> bool {
        while let Ok(cmd) = self.rx.recv() {
            match cmd {
                Cmd::Install => self.install(),
                Cmd::Key(key) => self.save_key(&key),
                Cmd::Restart(c) => self.config = c,
                _ => continue,
            }
            return true;
        }
        false
    }

    fn launch(&self, exe: &Path) -> std::io::Result<Child> {
        std::fs::create_dir_all(self.state())?;
        // Left behind when the player was ended the hard way.
        for old in ["ws.port", "ws.addr"] {
            let _ = std::fs::remove_file(self.state().join(old));
        }
        let log = std::fs::File::create(self.dir.join("player.log"))?;
        let c = &self.config;
        let mut cmd = Command::new(exe);
        cmd.args(["--device-name", &c.device, "--ws", "127.0.0.1:0", "--initial-volume", &c.volume.to_string()])
            .args(["--volume-normalization", &c.loudness])
            .arg("--data-dir")
            .arg(self.state())
            .arg("--cache-dir")
            .arg(self.dir.join("cache"));
        if c.exclusive {
            cmd.arg("--exclusive");
        }
        let child = cmd.stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log).creation_flags(CREATE_NO_WINDOW).spawn()?;
        self.leash.hold(&child);
        Ok(child)
    }

    fn wait_for_port(&self, child: &mut Child) -> Option<u16> {
        let file = self.state().join("ws.port");
        for _ in 0..300 {
            if let Some(port) = std::fs::read_to_string(&file).ok().and_then(|t| t.trim().parse().ok()) {
                return Some(port);
            }
            if !matches!(child.try_wait(), Ok(None)) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        None
    }

    /// The last line of the player's log.
    fn last_words(&self) -> String {
        let log = std::fs::read(self.dir.join("player.log")).unwrap_or_default();
        let log = String::from_utf8_lossy(&log).into_owned();
        log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim().chars().take(200).collect()
    }

    fn talk(&mut self, port: u16, mut child: Option<&mut Child>) -> End {
        let Ok(stream) = TcpStream::connect(("127.0.0.1", port)) else { return End::Lost };
        let _ = stream.set_nodelay(true);
        let Ok((mut ws, _)) = tungstenite::client(format!("ws://127.0.0.1:{port}/"), stream) else { return End::Lost };
        if ws.get_ref().set_nonblocking(true).is_err() {
            return End::Lost;
        }
        self.phase(Phase::Running);
        let mut now = Now { volume: self.config.volume, ..Now::default() };
        let mut checked = Instant::now();
        let mut announced: Option<Announcement> = None;
        loop {
            let mut news = false;
            loop {
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        let v: Value = serde_json::from_str(&t).unwrap_or_default();
                        let paired = now.paired;
                        match now.apply(&v) {
                            Some(e) if !e.is_empty() => self.out.send(Msg::Error(format!("Player: {e}"))),
                            _ => news = true,
                        }
                        if now.paired && (!paired || text(&v, "/type") == "track_changed") {
                            let ask = json!({"type": "command", "command": "get_queue", "limit": 50});
                            let _ = ws.send(Message::text(ask.to_string()));
                        }
                    }
                    Ok(Message::Close(_)) => return End::Lost,
                    Ok(_) => {}
                    Err(WsError::Io(e)) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => return End::Lost,
                }
            }
            if news {
                self.config.volume = now.volume;
                self.out.send(Msg::Now(Box::new(now.clone())));
            }
            match self.rx.recv_timeout(Duration::from_millis(20)) {
                Ok(Cmd::Install) => return End::Install,
                Ok(Cmd::Restart(c)) => {
                    self.config = c;
                    return End::Again;
                }
                // The key can only be changed while the player is not running.
                Ok(Cmd::Key(key)) => {
                    if let Some(child) = child.as_mut() {
                        let _ = child.kill();
                        let _ = child.wait();
                    }
                    self.save_key(&key);
                    return End::Again;
                }
                Ok(cmd) => {
                    for m in messages(&cmd, now.active) {
                        match ws.send(Message::text(m.to_string())) {
                            Err(WsError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                            Err(_) => return End::Lost,
                            Ok(()) => {}
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return End::Quit,
            }
            if checked.elapsed() > Duration::from_secs(1) {
                checked = Instant::now();
                if child.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) {
                    return End::Lost;
                }
                // Phones only need to find it here until it is paired, then Spotify knows it.
                let port = child.as_ref().filter(|_| !now.paired).and_then(|c| lan_port(c.id()));
                if port != announced.as_ref().map(|a| a.port) {
                    drop(announced.take());
                    announced = port.and_then(Announcement::new);
                }
            }
        }
    }

    fn save_key(&self, key: &str) {
        let run = || -> Result<(), String> {
            let exe = self.exe().ok_or("the player is not installed")?;
            if !good_key(key) {
                return Err("this is not a key: it must be one word without spaces".into());
            }
            std::fs::create_dir_all(self.state()).map_err(|e| e.to_string())?;
            // Through its input, so the key never appears in a list of running programs.
            let mut child = Command::new(exe)
                .arg("setup-api-key")
                .arg("--data-dir")
                .arg(self.state())
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| e.to_string())?;
            self.leash.hold(&child);
            if let Some(mut input) = child.stdin.take() {
                input.write_all(format!("{key}\n").as_bytes()).map_err(|e| e.to_string())?;
            }
            let status = child.wait().map_err(|e| e.to_string())?;
            if !status.success() {
                return Err("the player did not accept the key".into());
            }
            std::fs::write(self.dir.join("key-saved"), "").map_err(|e| e.to_string())
        };
        if let Err(e) = run() {
            self.out.send(Msg::Error(format!("Key not saved: {e}")));
        }
    }

    fn install(&self) {
        self.phase(Phase::Installing(0.0));
        if let Err(e) = self.download() {
            self.out.send(Msg::Error(format!("The player could not be installed: {e}")));
        }
    }

    fn download(&self) -> Result<(), String> {
        let (zip, version) = fetch(|share| self.phase(Phase::Installing(share)))?;
        stage(&zip, &version, &self.dir)?;
        swap(&self.dir)
    }
}

/// The server's mark for the file it has at the moment.
fn version<B>(answer: &ureq::http::Response<B>) -> Result<String, String> {
    if !answer.status().is_success() {
        return Err(format!("Spotify's server answered {}", answer.status()));
    }
    Ok(answer.headers().get("etag").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned())
}

/// Which version Spotify has now.
pub fn latest() -> Result<String, String> {
    version(&crate::api::agent().head(DOWNLOAD).call().map_err(|e| e.to_string())?)
}

/// Downloads the player. Returns the zip and its version, and reports the share that is done.
pub fn fetch(progress: impl Fn(f32)) -> Result<(Vec<u8>, String), String> {
    let request = crate::api::agent().get(DOWNLOAD).config().timeout_global(Some(Duration::from_secs(900))).build();
    let mut answer = request.call().map_err(|e| e.to_string())?;
    let version = version(&answer)?;
    let size = answer.body().content_length().unwrap_or(0);
    let mut body = answer.body_mut().with_config().limit(500_000_000).reader();
    let mut data = Vec::new();
    let mut part = vec![0u8; 256 * 1024];
    let mut shown = 0;
    loop {
        let n = body.read(&mut part).map_err(|e| e.to_string())?;
        if n == 0 {
            return Ok((data, version));
        }
        data.extend_from_slice(&part[..n]);
        let percent = (data.len() as u64 * 100).checked_div(size).unwrap_or(0);
        if percent > shown {
            shown = percent;
            progress(percent as f32 / 100.0);
        }
    }
}

/// Unpacks a player beside the one in use. Only a complete one gets the name `app.new`.
pub fn stage(zip: &[u8], version: &str, dir: &Path) -> Result<(), String> {
    let part = dir.join("app.part");
    let _ = std::fs::remove_dir_all(&part);
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    // `extract` refuses names that lead out of the folder.
    archive.extract(&part).map_err(|e| e.to_string())?;
    if find_exe(&part).is_none() {
        return Err("the download has no soloist.exe".into());
    }
    std::fs::write(part.join("etag"), version).map_err(|e| e.to_string())?;
    let new = dir.join("app.new");
    let _ = std::fs::remove_dir_all(&new);
    std::fs::rename(part, new).map_err(|e| e.to_string())
}

/// A downloaded player waits for the next start.
pub fn waiting(dir: &Path) -> bool {
    dir.join("app.new").exists()
}

/// Puts the waiting player, if any, in place of the old one, which must not be running.
fn swap(dir: &Path) -> Result<(), String> {
    if !waiting(dir) {
        return Ok(());
    }
    let (new, app, old) = (dir.join("app.new"), dir.join("app"), dir.join("app.old"));
    let _ = std::fs::remove_dir_all(&old);
    if app.exists() {
        // Fails as a whole while a file is in use, so there is always a complete player.
        std::fs::rename(&app, &old).map_err(|e| e.to_string())?;
    }
    if let Err(e) = std::fs::rename(new, &app) {
        let _ = std::fs::rename(old, app);
        return Err(e.to_string());
    }
    let _ = std::fs::remove_dir_all(old);
    Ok(())
}

/// The version in use, empty if unknown, and how long ago it was installed.
pub fn installed(dir: &Path) -> Option<(String, Duration)> {
    let app = dir.join("app");
    find_exe(&app)?;
    let mark = app.join("etag");
    let time = std::fs::metadata(&mark).or_else(|_| std::fs::metadata(&app)).and_then(|m| m.modified()).ok()?;
    Some((std::fs::read_to_string(mark).unwrap_or_default().trim().into(), time.elapsed().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_players_messages_are_followed() {
        let mut n = Now::default();
        n.apply(&json!({"type":"auth_state","logged_in":true,"is_active":false,"device_name":"x"}));
        assert!(n.paired && !n.active && !n.playing());
        let ts = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64 - 2000;
        n.apply(&json!({"type":"playback_state","status":"playing","audio_quality":{"tier":"lossless","source_bit_depth":24},
            "item":{"uri":"spotify:track:a","decorations":{"identity":{"name":"A"},"playback":{"duration_ms":60000}}},
            "context":{"uri":"spotify:playlist:p","decorations":{"identity":{"name":"P"}}},
            "position":{"position_ms":10000,"timestamp_ms":ts,"speed":1.0},"volume":65,"is_active":true,
            "options":{"shuffle":true,"repeat":"track"}}));
        assert!(n.playing() && n.active && n.shuffle);
        assert_eq!((n.volume, n.repeat, n.quality.as_str(), n.context.name.as_str()), (65, Repeat::Song, "Lossless 24-bit", "P"));
        assert!((11_990..12_400).contains(&n.position_ms()), "{}", n.position_ms());
        n.apply(&json!({"type":"playback_changed","status":"paused"}));
        let p = n.position_ms();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!((n.position_ms(), n.playing()), (p, false));
        // Never past the end of the song.
        n.apply(&json!({"type":"position_sync","position":{"position_ms":99999,"speed":1.0}}));
        assert_eq!(n.position_ms(), 60000);
        n.apply(&json!({"type":"queue_changed","upcoming":[{"item":{"uri":"spotify:track:b"}},{"item":{"uri":""}}]}));
        assert_eq!((n.upcoming.len(), n.until_talk()), (1, 1));
        // The DJ talks after two more songs.
        n.apply(&json!({"type":"queue_changed","upcoming":[{"item":{"uri":"spotify:track:b"}},{"item":{"uri":"spotify:track:c"}},
            {"item":{"uri":"spotify:media:c","entity_type":"unknown"}},{"item":{"uri":"spotify:track:d"}}]}));
        assert_eq!((n.until_talk(), n.upcoming[2].name.as_str()), (3, "DJ"));
        n.apply(&json!({"type":"queue_changed","upcoming":[]}));
        assert_eq!(n.until_talk(), 1);
        assert_eq!(n.apply(&json!({"type":"error","message":"no"})).as_deref(), Some("no"));
        assert_eq!(n.apply(&json!({"type":"something_new"})), None);
    }

    #[test]
    fn commands_come_in_the_documented_order() {
        let names = |c: Cmd, active| messages(&c, active).iter().map(|m| format!("{} {}", text(m, "/command"), m["enabled"])).collect::<Vec<_>>();
        assert_eq!(names(Cmd::Repeat(Repeat::Song), true), ["set_repeat_context false", "set_repeat_track true"]);
        assert_eq!(names(Cmd::Repeat(Repeat::List), true), ["set_repeat_track false", "set_repeat_context true"]);
        assert_eq!(names(Cmd::Play(None), false), ["activate null", "play null"]);
        assert_eq!(names(Cmd::Play(None), true), ["play null"]);
        assert_eq!(messages(&Cmd::Volume(200), true)[0]["volume"], 100);
        assert!(good_key("abc-123_X") && !good_key("two words") && !good_key("") && !good_key("line\nbreak"));
    }

    #[test]
    fn a_new_player_replaces_the_old_one_only_when_complete() {
        let dir = std::env::temp_dir().join(format!("tonearm-player-{}", std::process::id()));
        let pack = |name: &str| {
            let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
            z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(name.as_bytes()).unwrap();
            z.finish().unwrap().into_inner()
        };
        assert_eq!(installed(&dir), None);
        stage(&pack("soloist.exe"), "one", &dir).unwrap();
        swap(&dir).unwrap();
        for bad in [&pack("readme.txt")[..], b"not a zip", &pack("../../soloist.exe")] {
            assert!(stage(bad, "bad", &dir).is_err());
            assert!(!waiting(&dir));
        }
        assert_eq!(find_exe(&dir.join("app")), Some(dir.join("app/soloist.exe")));
        // An update waits beside the old one until that has ended.
        stage(&pack("folder/soloist.exe"), "two", &dir).unwrap();
        assert!(waiting(&dir));
        assert_eq!(installed(&dir).unwrap().0, "one");
        let in_use = std::fs::File::open(dir.join("app/soloist.exe")).unwrap();
        assert!(swap(&dir).is_err());
        assert!(waiting(&dir) && installed(&dir).unwrap().0 == "one", "nothing is lost while the old one is in use");
        drop(in_use);
        swap(&dir).unwrap();
        assert!(!waiting(&dir) && installed(&dir).unwrap().0 == "two");
        assert!(find_exe(&dir.join("app")).unwrap().ends_with("folder/soloist.exe"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
