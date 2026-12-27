//! Spotify's Web API: login, library, search, playlists. Everything here runs on worker threads;
//! the window sends a [`Job`] and gets a [`Msg`] back.

use crate::model::{Card, Track, list, seconds, split, text};
use crate::player::Cmd;
use crate::{Msg, Outbox, secret};
use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The address to enter as "Redirect URI" in Spotify's dashboard.
pub const REDIRECT: &str = "http://127.0.0.1:8898/callback";
const SCOPES: &str = "user-library-read user-library-modify playlist-read-private playlist-modify-public \
playlist-modify-private user-follow-read user-follow-modify user-top-read user-read-recently-played \
user-read-playback-state user-modify-playback-state";

#[derive(Clone, Debug, PartialEq)]
pub enum Fail {
    /// The user has to log in (again).
    Login,
    Offline(String),
    /// Spotify asks to wait this many seconds.
    Wait(u64),
    /// No calls left for now.
    Quota,
    Other(u16, String),
    /// From another site, ready to be read.
    Elsewhere(String),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Fail::Login => write!(f, "Please log in to Spotify again"),
            Fail::Offline(e) => write!(f, "Spotify cannot be reached ({e})"),
            Fail::Wait(s) => write!(f, "Spotify asks to wait {s} seconds"),
            Fail::Quota => write!(f, "Spotify's limit for your app is used up, try again later"),
            Fail::Other(code, e) => write!(f, "Spotify says: {e} ({code})"),
            Fail::Elsewhere(e) => write!(f, "{e}"),
        }
    }
}

/// A part of a list. `next` is where the following part starts.
#[derive(Clone, Debug, Default)]
pub struct Batch {
    pub head: Option<Card>,
    pub tracks: Vec<Track>,
    pub cards: Vec<Card>,
    pub total: usize,
    pub next: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Job {
    /// Open the browser and wait for the user to allow the app.
    Login { client_id: String },
    Logout,
    Me,
    /// Read a list. For the keys see [`Web::fetch`].
    List { key: String, at: Option<String> },
    /// Are these in the user's library?
    Saved(Vec<String>),
    Save { uri: String, on: bool },
    /// Play `uris` from `start`, or the list `context` from the song `start`.
    Play { context: String, uris: Vec<String>, start: String, device: String },
    AddTo { playlist: Card, tracks: Vec<String> },
    RemoveFrom { playlist: String, track: String },
    Create { name: String },
}

struct Token {
    access: String,
    until: Instant,
}

pub struct Web {
    http: ureq::Agent,
    api: String,
    accounts: String,
    dir: PathBuf,
    login: Mutex<secret::Login>,
    token: Mutex<Option<Token>>,
    /// No calls before this moment, because Spotify asked for a pause.
    pause: Mutex<Instant>,
    me: Mutex<String>,
    device: Mutex<String>,
}

pub fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(30)))
        .user_agent("tonearm")
        .tls_config(tls)
        .build()
        .into()
}

pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn decode(s: &str) -> String {
    let mut out = Vec::new();
    let mut rest = s.as_bytes();
    while let [b, tail @ ..] = rest {
        let hex = tail.get(..2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b, hex) {
            (b'%', Some(n)) => {
                out.push(n);
                rest = &tail[2..];
            }
            _ => {
                out.push(if *b == b'+' { b' ' } else { *b });
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect::<Vec<_>>().join("&")
}

fn random() -> String {
    let mut bytes = [0u8; 48];
    getrandom::fill(&mut bytes).expect("Windows gives random numbers");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

impl Web {
    pub fn new(dir: PathBuf, api: &str, accounts: &str) -> Web {
        Web {
            http: agent(),
            api: api.into(),
            accounts: accounts.into(),
            login: Mutex::new(secret::load(&dir)),
            dir,
            token: Mutex::new(None),
            pause: Mutex::new(Instant::now()),
            me: Mutex::default(),
            device: Mutex::default(),
        }
    }

    pub fn client_id(&self) -> String {
        self.login.lock().unwrap().client_id.clone()
    }

    pub fn logged_in(&self) -> bool {
        !self.login.lock().unwrap().refresh_token.is_empty()
    }

    /// Asks the login server for a token and keeps it.
    fn get_token(&self, fields: &[(&str, &str)], client_id: &str) -> Result<Token, Fail> {
        let sent = self
            .http
            .post(format!("{}/api/token", self.accounts))
            .header("Content-Type", "application/x-www-form-urlencoded")
            .send(form(fields));
        let mut answer = sent.map_err(|e| Fail::Offline(e.to_string()))?;
        let code = answer.status().as_u16();
        let v: Value = answer.body_mut().read_json().unwrap_or_default();
        if code != 200 {
            return Err(match text(&v, "/error") {
                "invalid_grant" => Fail::Login,
                _ if code == 429 || code >= 500 => Fail::Wait(30),
                e => Fail::Other(code, format!("{e} {}", text(&v, "/error_description")).trim().to_owned()),
            });
        }
        let access = text(&v, "/access_token").to_owned();
        if access.is_empty() {
            return Err(Fail::Other(code, "the login answer has no token".into()));
        }
        // Spotify may replace the long lived token at any time; the old one then stops working.
        let refresh = text(&v, "/refresh_token");
        let mut login = self.login.lock().unwrap();
        if !refresh.is_empty() && (login.refresh_token != refresh || login.client_id != client_id) {
            *login = secret::Login { client_id: client_id.into(), refresh_token: refresh.into() };
            secret::save(&self.dir, &login).map_err(|e| Fail::Other(0, format!("the login could not be saved: {e}")))?;
        }
        let seconds = v["expires_in"].as_u64().unwrap_or(3600);
        Ok(Token { access, until: Instant::now() + Duration::from_secs(seconds.saturating_sub(60)) })
    }

    fn access(&self) -> Result<String, Fail> {
        // Held while asking, so that two threads never use up the same refresh token.
        let mut token = self.token.lock().unwrap();
        if let Some(t) = token.as_ref().filter(|t| t.until > Instant::now()) {
            return Ok(t.access.clone());
        }
        let login = self.login.lock().unwrap().clone();
        if login.refresh_token.is_empty() {
            return Err(Fail::Login);
        }
        let fields = [("grant_type", "refresh_token"), ("refresh_token", &login.refresh_token), ("client_id", &login.client_id)];
        match self.get_token(&fields, &login.client_id) {
            Ok(t) => Ok(token.insert(t).access.clone()),
            Err(Fail::Login) => {
                self.forget();
                Err(Fail::Login)
            }
            Err(e) => Err(e),
        }
    }

    /// Removes the login from this PC. The Client ID stays, it is no secret.
    fn forget(&self) {
        let mut login = self.login.lock().unwrap();
        login.refresh_token.clear();
        let _ = secret::save(&self.dir, &login);
    }

    pub fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Fail> {
        let mut renewed = false;
        for _ in 0..4 {
            let pause = self.pause.lock().unwrap().saturating_duration_since(Instant::now());
            if pause > Duration::from_secs(10) {
                return Err(Fail::Wait(pause.as_secs()));
            }
            std::thread::sleep(pause);
            let request = ureq::http::Request::builder()
                .method(method)
                .uri(format!("{}{path}", self.api))
                .header("Authorization", format!("Bearer {}", self.access()?))
                .header("Content-Type", "application/json");
            let bytes = body.as_ref().map(Value::to_string).unwrap_or_default();
            let sent = match request.body(bytes) {
                Ok(r) => self.http.run(r),
                Err(e) => return Err(Fail::Other(0, e.to_string())),
            };
            let mut answer = sent.map_err(|e| Fail::Offline(e.to_string()))?;
            let code = answer.status().as_u16();
            let wait = answer.headers().get("retry-after").and_then(|h| h.to_str().ok()?.parse::<u64>().ok());
            let raw = answer.body_mut().with_config().limit(20_000_000).read_to_string().unwrap_or_default();
            let v: Value = serde_json::from_str(&raw).unwrap_or_default();
            match code {
                200..=299 => return Ok(v),
                401 if !renewed => {
                    renewed = true;
                    *self.token.lock().unwrap() = None;
                }
                401 => return Err(Fail::Login),
                429 if text(&v, "/error/reason") == "QUOTA_EXCEEDED" => return Err(Fail::Quota),
                429 => *self.pause.lock().unwrap() = Instant::now() + Duration::from_secs(wait.unwrap_or(5).max(1)),
                500..=599 if method == "GET" => std::thread::sleep(Duration::from_secs(1)),
                _ => {
                    let e = text(&v, "/error/message");
                    return Err(Fail::Other(code, if e.is_empty() { "no reason given".into() } else { e.into() }));
                }
            }
        }
        Err(Fail::Wait(self.pause.lock().unwrap().saturating_duration_since(Instant::now()).as_secs().max(5)))
    }

    fn get(&self, path: &str) -> Result<Value, Fail> {
        self.call("GET", path, None)
    }

    fn me(&self) -> Result<Card, Fail> {
        let v = self.get("/me")?;
        *self.me.lock().unwrap() = text(&v, "/id").into();
        Ok(Card {
            uri: text(&v, "/uri").into(),
            name: match text(&v, "/display_name") {
                "" => text(&v, "/id").into(),
                n => n.into(),
            },
            sub: text(&v, "/product").into(),
            cover: Card::web(&v, "").map(|c| c.cover).unwrap_or_default(),
            ..Card::default()
        })
    }

    /// Reads a part of a list. `at` is the `next` of the part before. Keys:
    /// `liked`, `recents`, `playlists`, `albums`, `artists`, `top-tracks`, `top-artists`,
    /// `album:ID`, `playlist:ID`, `artist:ID`, `releases:album:ID`, `releases:single:ID`,
    /// `songs-by:NAME`, `track:ID`, `find:WORDS` for some of everything, and `search:track:WORDS`
    /// (or album, artist, playlist) for all of one kind.
    pub fn fetch(&self, key: &str, at: Option<&str>) -> Result<Batch, Fail> {
        let me = self.me.lock().unwrap().clone();
        let from: usize = at.and_then(|a| a.parse().ok()).unwrap_or(0);
        let track = |v: &[Value], inner: &str| -> Vec<Track> {
            v.iter().filter_map(|i| Track::web(i.pointer(inner).unwrap_or(&Value::Null))).collect()
        };
        let cards = |v: &[Value], inner: &str| -> Vec<Card> {
            v.iter().filter_map(|i| Card::web(i.pointer(inner).unwrap_or(&Value::Null), &me)).collect()
        };
        // `v` is Spotify's list object. Entries that are gone still count for the next offset.
        let batch = |v: &Value, tracks: Vec<Track>, cards: Vec<Card>| Batch {
            total: v["total"].as_u64().unwrap_or(0) as usize,
            next: v["next"].is_string().then(|| (from + list(v, "/items").len()).to_string()).filter(|_| !list(v, "/items").is_empty()),
            tracks,
            cards,
            head: None,
        };
        let (kind, rest) = key.split_once(':').unwrap_or((key, ""));
        Ok(match kind {
            "liked" => {
                let v = self.get(&format!("/me/tracks?limit=50&offset={from}"))?;
                let song = |i: &Value| Track::web(&i["track"]).map(|t| Track { added: seconds(text(i, "/added_at")), ..t });
                batch(&v, list(&v, "/items").iter().filter_map(song).collect(), vec![])
            }
            "recents" => {
                let v = self.get("/me/player/recently-played?limit=50")?;
                let mut tracks: Vec<Track> = Vec::new();
                for t in track(list(&v, "/items"), "/track") {
                    if !tracks.iter().any(|o| o.uri == t.uri) {
                        tracks.push(t);
                    }
                }
                Batch { total: tracks.len(), tracks, ..Batch::default() }
            }
            "playlists" => {
                let v = self.get(&format!("/me/playlists?limit=50&offset={from}"))?;
                batch(&v, vec![], cards(list(&v, "/items"), ""))
            }
            "albums" => {
                let v = self.get(&format!("/me/albums?limit=50&offset={from}"))?;
                batch(&v, vec![], cards(list(&v, "/items"), "/album"))
            }
            "artists" => {
                let after = at.map(|a| format!("&after={}", encode(a))).unwrap_or_default();
                let v = self.get(&format!("/me/following?type=artist&limit=50{after}"))?;
                Batch {
                    cards: cards(list(&v, "/artists/items"), ""),
                    total: v.pointer("/artists/total").and_then(Value::as_u64).unwrap_or(0) as usize,
                    next: Some(text(&v, "/artists/cursors/after").to_owned()).filter(|a| !a.is_empty()),
                    ..Batch::default()
                }
            }
            "top-tracks" => {
                let v = self.get("/me/top/tracks?limit=50&time_range=short_term")?;
                let tracks = track(list(&v, "/items"), "");
                Batch { total: tracks.len(), tracks, ..Batch::default() }
            }
            "top-artists" => {
                let v = self.get("/me/top/artists?limit=30&time_range=short_term")?;
                let cards = cards(list(&v, "/items"), "");
                Batch { total: cards.len(), cards, ..Batch::default() }
            }
            "album" => {
                let mut head = None;
                let v = if from == 0 {
                    let v = self.get(&format!("/albums/{}", encode(rest)))?;
                    head = Some(v.clone());
                    v["tracks"].clone()
                } else {
                    self.get(&format!("/albums/{}/tracks?limit=50&offset={from}", encode(rest)))?
                };
                let mut tracks = track(list(&v, "/items"), "");
                // Songs inside an album do not repeat the album and its cover.
                let head = head.and_then(|h| Card::web(&h, &me));
                if let Some(h) = &head {
                    for t in &mut tracks {
                        t.cover = h.cover.clone();
                        t.album = crate::model::Link { name: h.name.clone(), uri: h.uri.clone() };
                    }
                }
                Batch { head, ..batch(&v, tracks, vec![]) }
            }
            "playlist" => {
                let id = encode(rest);
                let head = if from == 0 { Card::web(&self.get(&format!("/playlists/{id}"))?, &me) } else { None };
                let v = match self.get(&format!("/playlists/{id}/items?limit=100&offset={from}")) {
                    // Spotify only lists the songs of playlists the user owns or shares.
                    Err(Fail::Other(403 | 404, _)) if head.is_some() => json!({}),
                    other => other?,
                };
                let entry = |i: &Value| Track::web(&i["item"]).or_else(|| Track::web(&i["track"]));
                let tracks = list(&v, "/items").iter().filter_map(entry).collect();
                Batch { head, ..batch(&v, tracks, vec![]) }
            }
            "artist" => Batch { head: Card::web(&self.get(&format!("/artists/{}", encode(rest)))?, &me), ..Batch::default() },
            "releases" => {
                let (group, id) = rest.split_once(':').unwrap_or(("album", rest));
                let v = self.get(&format!("/artists/{}/albums?include_groups={group}&limit=10&offset={from}", encode(id)))?;
                batch(&v, vec![], cards(list(&v, "/items"), ""))
            }
            // There is no list of an artist's popular songs any more; search sorts by fame.
            "songs-by" => {
                let v = self.get(&format!("/search?type=track&limit=10&offset={from}&q={}", encode(&format!("artist:\"{rest}\""))))?;
                let mut b = batch(&v["tracks"], track(list(&v, "/tracks/items"), ""), vec![]);
                b.tracks.retain(|t| t.artists.iter().any(|a| a.name.eq_ignore_ascii_case(rest)));
                b
            }
            "track" => {
                let v = self.get(&format!("/tracks/{}", encode(rest)))?;
                Batch { tracks: Track::web(&v).into_iter().collect(), total: 1, ..Batch::default() }
            }
            "find" => {
                let v = self.get(&format!("/search?type=track,artist,album,playlist&limit=10&q={}", encode(rest)))?;
                let found = ["artists", "albums", "playlists"].iter().flat_map(|k| cards(list(&v[*k], "/items"), "")).collect();
                Batch { tracks: track(list(&v["tracks"], "/items"), ""), cards: found, ..Batch::default() }
            }
            "search" => {
                let (what, words) = rest.split_once(':').unwrap_or(("track", rest));
                let v = self.get(&format!("/search?type={what}&limit=10&offset={from}&q={}", encode(words)))?;
                let part = &v[format!("{what}s").as_str()];
                if what == "track" {
                    batch(part, track(list(part, "/items"), ""), vec![])
                } else {
                    batch(part, vec![], cards(list(part, "/items"), ""))
                }
            }
            _ => return Err(Fail::Other(0, format!("unknown list {key}"))),
        })
    }

    fn saved(&self, uris: &[String]) -> Result<Vec<(String, bool)>, Fail> {
        let v = self.get(&format!("/me/library/contains?uris={}", encode(&uris.join(","))))?;
        let flags = v.as_array().map_or(&[][..], Vec::as_slice);
        Ok(uris.iter().cloned().zip(flags.iter().map(|f| f == true)).collect())
    }

    fn device(&self, name: &str) -> Result<String, Fail> {
        let known = self.device.lock().unwrap().clone();
        if !known.is_empty() {
            return Ok(known);
        }
        let v = self.get("/me/player/devices")?;
        let found = list(&v, "/devices").iter().find(|d| text(d, "/name") == name).map(|d| text(d, "/id").to_owned());
        let id = found.filter(|i| !i.is_empty()).ok_or(Fail::Other(404, format!("the player \"{name}\" is not in Spotify's device list yet")))?;
        *self.device.lock().unwrap() = id.clone();
        Ok(id)
    }

    /// Starts a song inside its list, which the player's own interface cannot do.
    fn play(&self, context: &str, uris: &[String], start: &str, device: &str) -> Result<(), Fail> {
        // Only these three can be played as a list by address.
        let body = if ["album", "artist", "playlist"].contains(&split(context).0) {
            match start {
                "" => json!({"context_uri": context}),
                _ if split(context).0 == "artist" => json!({"uris": uris, "offset": {"uri": start}}),
                _ => json!({"context_uri": context, "offset": {"uri": start}}),
            }
        } else {
            json!({"uris": uris, "offset": {"uri": start}})
        };
        let id = self.device(device)?;
        let result = self.call("PUT", &format!("/me/player/play?device_id={}", encode(&id)), Some(body));
        if result.is_err() {
            // The player may have a new id after a restart.
            self.device.lock().unwrap().clear();
        }
        result.map(|_| ())
    }

    /// Opens the browser at Spotify's own login page and waits until the user has allowed the app.
    fn login(&self, client_id: &str, open: &dyn Fn(String)) -> Result<(), Fail> {
        ask_browser(&format!("{}/authorize", self.accounts), &[("client_id", client_id), ("scope", SCOPES)], open, &|code, verifier| {
            let fields = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", REDIRECT), ("client_id", client_id), ("code_verifier", verifier)];
            *self.token.lock().unwrap() = Some(self.get_token(&fields, client_id)?);
            Ok(())
        })
    }
}

/// Counts logins, so that starting a new one ends the wait of the old one.
static ATTEMPT: AtomicU32 = AtomicU32::new(0);

/// Opens the browser at the login page `page` and waits until the user has allowed the app.
/// `finish` gets the code from there, and the secret that belongs to it.
pub fn ask_browser(page: &str, fields: &[(&str, &str)], open: &dyn Fn(String), finish: &dyn Fn(&str, &str) -> Result<(), Fail>) -> Result<(), Fail> {
    let other = |e: std::io::Error| Fail::Other(0, format!("port 8898 of this PC cannot be used: {e}"));
    let attempt = ATTEMPT.fetch_add(1, Ordering::SeqCst) + 1;
    let begin = Instant::now();
    // An earlier attempt gives the port back within a moment.
    let listener = loop {
        match std::net::TcpListener::bind("127.0.0.1:8898") {
            Ok(l) => break l,
            Err(e) if begin.elapsed() > Duration::from_secs(3) => return Err(other(e)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    listener.set_nonblocking(true).map_err(other)?;
    let (verifier, state) = (random(), random());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(&verifier));
    let ours = [("response_type", "code"), ("redirect_uri", REDIRECT), ("state", &state), ("code_challenge_method", "S256"), ("code_challenge", &challenge)];
    open(format!("{page}?{}&{}", form(fields), form(&ours)));
    while begin.elapsed() < Duration::from_secs(600) {
        if ATTEMPT.load(Ordering::SeqCst) != attempt {
            return Err(Fail::Other(0, "a newer login was started".into()));
        }
        let Ok((mut stream, _)) = listener.accept() else {
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        let Some(answer) = read_callback(&mut stream, &state) else { continue };
        let page = |title: &str, line: &str| {
            format!("<!doctype html><meta charset=utf-8><title>Tonearm</title><body style=\"font:18px system-ui;background:#1d1c22;color:#eee;display:grid;place-content:center;height:90vh;text-align:center\"><h2>{title}</h2><p>{line}</p>")
        };
        let result = answer.and_then(|code| finish(&code, &verifier));
        let html = match &result {
            Ok(()) => page("You are logged in", "You can close this tab and go back to Tonearm."),
            Err(_) => page("The login did not work", "Go back to Tonearm to see why, then try again."),
        };
        let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}", html.len());
        return result;
    }
    Err(Fail::Other(0, "nobody finished the login in the browser within ten minutes".into()))
}

/// Reads the browser's request. `None` is something else than the answer to this login.
fn read_callback(stream: &mut std::net::TcpStream, state: &str) -> Option<Result<String, Fail>> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut head = Vec::new();
    let mut part = [0u8; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16_384 {
        match stream.read(&mut part) {
            Ok(n) if n > 0 => head.extend_from_slice(&part[..n]),
            _ => break,
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let path = head.strip_prefix("GET ").and_then(|h| h.split(' ').next()).unwrap_or("");
    let fields: Vec<(String, String)> = path
        .strip_prefix("/callback?")
        .unwrap_or("")
        .split('&')
        .filter_map(|f| f.split_once('='))
        .map(|(k, v)| (k.to_owned(), decode(v)))
        .collect();
    let field = |name: &str| fields.iter().find(|f| f.0 == name).map(|f| f.1.clone());
    if field("state").as_deref() != Some(state) {
        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        return None;
    }
    Some(match field("code") {
        Some(code) => Ok(code),
        None => Err(Fail::Other(0, match field("error").as_deref() {
            Some("access_denied") => "the login was cancelled in the browser".into(),
            e => format!("login error {}", e.unwrap_or("unknown")),
        })),
    })
}

/// Starts the worker threads. Jobs for the player that need no answer go to `player`.
pub fn start(web: Arc<Web>, out: Outbox, player: Sender<Cmd>) -> Sender<Job> {
    let (tx, rx) = channel::<Job>();
    let rx = Arc::new(Mutex::new(rx));
    for _ in 0..3 {
        let (web, out, player, rx) = (web.clone(), out.clone(), player.clone(), rx.clone());
        std::thread::spawn(move || {
            while let Some(job) = next(&rx) {
                run(&web, &out, &player, job);
            }
        });
    }
    tx
}

pub fn next<T>(rx: &Mutex<Receiver<T>>) -> Option<T> {
    rx.lock().unwrap().recv().ok()
}

fn run(web: &Arc<Web>, out: &Outbox, player: &Sender<Cmd>, job: Job) {
    let note = |r: Result<String, Fail>| match r {
        Ok(text) => out.send(Msg::Toast(text)),
        Err(Fail::Login) => out.send(Msg::LoggedOut),
        Err(e) => out.send(Msg::Error(e.to_string())),
    };
    match job {
        // It waits for the user, so it gets a thread of its own.
        Job::Login { client_id } => {
            let (web, out) = (web.clone(), out.clone());
            std::thread::spawn(move || {
                let open = |url: String| out.send(Msg::Open(url));
                out.send(Msg::Login(web.login(&client_id, &open).map_err(|e| e.to_string())));
            });
        }
        Job::Logout => {
            *web.token.lock().unwrap() = None;
            web.forget();
            out.send(Msg::LoggedOut);
        }
        Job::Me => out.send(Msg::Me(web.me())),
        Job::List { key, at } => {
            // Which playlists are the user's own depends on knowing the user.
            if web.me.lock().unwrap().is_empty() && (key.starts_with("playlist") || key.starts_with("search:playlist") || key.starts_with("find")) {
                let _ = web.me();
            }
            let result = web.fetch(&key, at.as_deref());
            out.send(Msg::List { first: at.is_none(), key, result });
        }
        Job::Saved(uris) => out.send(Msg::Saved(uris.clone(), web.saved(&uris).unwrap_or_default())),
        Job::Save { uri, on } => {
            let result = web.call(if on { "PUT" } else { "DELETE" }, &format!("/me/library?uris={}", encode(&uri)), None);
            if let Err(e) = result {
                // Show the heart as it really is.
                out.send(Msg::Saved(vec![], vec![(uri, !on)]));
                note(Err(e));
            } else {
                out.send(Msg::Changed(match split(&uri).0 {
                    "track" => "liked",
                    "artist" => "artists",
                    "playlist" => "playlists",
                    _ => "albums",
                }.into()));
            }
        }
        Job::Play { context, uris, start, device } => {
            if let Err(e) = web.play(&context, &uris, &start, &device) {
                // The player can start a list from the top or one song by itself.
                let uri = if start.is_empty() { context } else { start };
                let _ = player.send(Cmd::Play(Some(uri)));
                if !matches!(e, Fail::Other(404, _)) {
                    note(Err(e));
                }
            }
        }
        Job::AddTo { playlist, tracks } => {
            let id = split(&playlist.uri).1.to_owned();
            let mut result = Ok(());
            for part in tracks.chunks(100) {
                result = result.and_then(|()| web.call("POST", &format!("/playlists/{}/items", encode(&id)), Some(json!({"uris": part}))).map(|_| ()));
            }
            if result.is_ok() {
                out.send(Msg::Changed(format!("playlist:{id}")));
            }
            note(result.map(|()| format!("Added to {}", playlist.name)));
        }
        Job::RemoveFrom { playlist, track } => {
            let id = split(&playlist).1;
            let result = web.call("DELETE", &format!("/playlists/{}/items", encode(id)), Some(json!({"items": [{"uri": track}]})));
            out.send(Msg::Changed(format!("playlist:{id}")));
            note(result.map(|_| "Removed from the playlist".into()));
        }
        Job::Create { name } => {
            let result = web.call("POST", "/me/playlists", Some(json!({"name": name, "public": false})));
            out.send(Msg::Changed("playlists".into()));
            note(result.map(|_| format!("Playlist \"{name}\" created")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_escaped_and_read_back() {
        let odd = "a b&c=ü/\"%2B+";
        assert_eq!(decode(&encode(odd)), odd);
        assert_eq!(decode("a+b%"), "a b%");
        assert!(random() != random() && random().len() == 64);
    }
}
