//! YouTube in Tonearm's own look: searching and the user's playlists, likes and channels through
//! YouTube's Data API, with the user's own key or login. Playing is in `deck.rs`. Its rules want the
//! player at least 200 pixels high, not covered, and never playing where nobody sees it.

use crate::api::{self, Batch, Fail};
use crate::app::Tonearm;
use crate::deck::Site;
use crate::model::{Card, Cover, Link, Track, harmless, list, names, plain, split, text};
use crate::parts::entered;
use crate::{Msg, Outbox, secret};
use rust_glass::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the lists are called. The others are `youtube:playlist:ID` and `youtube:channel:ID`.
const POPULAR: &str = "youtube:popular";
const PLAYLISTS: &str = "youtube:playlists";
const CHANNELS: &str = "youtube:channels";
const LIKED: &str = "youtube:playlist:LL";
/// With the words after it.
pub const FIND: &str = "youtube:find:";
/// With the video YouTube makes the mix for.
pub const MIX: &str = "youtube:mix:";

const KEY_FILE: &str = "youtube.bin";
const LOGIN_FILE: &str = "google.bin";
const SCOPE: &str = "https://www.googleapis.com/auth/youtube.readonly";

/// The user's own access to Google.
#[derive(Clone, Default, Serialize, Deserialize)]
struct Account {
    client_id: String,
    client_secret: String,
    refresh_token: String,
}

/// Where Google's servers are.
pub struct Servers {
    pub api: String,
    pub token: String,
    pub login: String,
}

impl Servers {
    pub fn google() -> Servers {
        Servers {
            api: "https://www.googleapis.com/youtube/v3".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            login: "https://accounts.google.com/o/oauth2/v2/auth".into(),
        }
    }

    pub fn demo(base: &str) -> Servers {
        Servers { api: format!("{base}/youtube/v3"), token: format!("{base}/api/token"), login: format!("{base}/authorize") }
    }
}

pub struct Google {
    http: ureq::Agent,
    servers: Servers,
    dir: PathBuf,
    key: Mutex<String>,
    account: Mutex<Account>,
    token: Mutex<Option<(String, Instant)>>,
}

fn fail<T>(why: impl Into<String>) -> Result<T, Fail> {
    Err(Fail::Elsewhere(why.into()))
}

impl Google {
    pub fn new(dir: &Path, servers: Servers, demo: bool) -> Google {
        if demo {
            let account = Account { client_id: "demo-client".into(), client_secret: "demo-secret".into(), refresh_token: "demo".into() };
            return Google { http: api::agent(), servers, dir: dir.into(), key: Mutex::new("demo".into()), account: Mutex::new(account), token: Mutex::default() };
        }
        let key = secret::kept(dir, KEY_FILE).and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
        let account = secret::kept(dir, LOGIN_FILE).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Google { http: api::agent(), servers, dir: dir.into(), key: Mutex::new(key), account: Mutex::new(account), token: Mutex::default() }
    }

    fn logged_in(&self) -> bool {
        !self.account.lock().unwrap().refresh_token.is_empty()
    }

    fn usable(&self) -> bool {
        self.logged_in() || !self.key.lock().unwrap().is_empty()
    }

    fn keep_key(&self, key: &str) -> Result<(), String> {
        *self.key.lock().unwrap() = key.into();
        secret::keep(&self.dir, KEY_FILE, key.as_bytes())
    }

    fn keep_account(&self, a: Account) -> Result<(), String> {
        let bytes = serde_json::to_vec(&a).map_err(|e| e.to_string())?;
        *self.account.lock().unwrap() = a;
        secret::keep(&self.dir, LOGIN_FILE, &bytes)
    }

    /// The Client ID and secret stay for the next login.
    fn log_out(&self) {
        *self.token.lock().unwrap() = None;
        let a = Account { refresh_token: String::new(), ..self.account.lock().unwrap().clone() };
        let _ = self.keep_account(a);
    }

    /// Asks for a token. Returns the lasting one too, which only a new login brings.
    fn ask_token(&self, a: &Account, fields: &[(&str, &str)]) -> Result<((String, Instant), String), Fail> {
        let ours = [("client_id", a.client_id.as_str()), ("client_secret", &a.client_secret)];
        let body = format!("{}&{}", api::form(fields), api::form(&ours));
        let sent = self.http.post(&self.servers.token).header("Content-Type", "application/x-www-form-urlencoded").send(body);
        let Ok(mut answer) = sent else { return fail("Google cannot be reached") };
        let v: Value = answer.body_mut().read_json().unwrap_or_default();
        let access = text(&v, "/access_token");
        if access.is_empty() {
            return match text(&v, "/error") {
                "invalid_grant" => Err(Fail::Login),
                "invalid_client" | "unauthorized_client" => fail("Google does not accept this Client ID and secret"),
                e => fail(format!("Google says: {e} {}", text(&v, "/error_description"))),
            };
        }
        let seconds = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(60);
        Ok(((access.into(), Instant::now() + Duration::from_secs(seconds)), text(&v, "/refresh_token").into()))
    }

    fn access(&self) -> Result<String, Fail> {
        let mut token = self.token.lock().unwrap();
        if let Some(t) = token.as_ref().filter(|t| t.1 > Instant::now()) {
            return Ok(t.0.clone());
        }
        let a = self.account.lock().unwrap().clone();
        if a.refresh_token.is_empty() {
            return fail("Log in to Google for this");
        }
        match self.ask_token(&a, &[("grant_type", "refresh_token"), ("refresh_token", &a.refresh_token)]) {
            Ok((t, _)) => Ok(token.insert(t).0.clone()),
            Err(Fail::Login) => {
                drop(token);
                self.log_out();
                fail("Google wants you to log in again")
            }
            Err(e) => Err(e),
        }
    }

    /// Opens the browser at Google's own login page and waits for the user.
    fn login(&self, client_id: &str, client_secret: &str, open: &dyn Fn(String)) -> Result<(), Fail> {
        let a = Account { client_id: client_id.into(), client_secret: client_secret.into(), refresh_token: String::new() };
        let fields = [("client_id", client_id), ("scope", SCOPE), ("access_type", "offline"), ("prompt", "consent")];
        api::ask_browser(&self.servers.login, &fields, open, &|code, verifier| {
            let fields = [("grant_type", "authorization_code"), ("code", code), ("redirect_uri", api::REDIRECT), ("code_verifier", verifier)];
            let (token, refresh) = match self.ask_token(&a, &fields) {
                Err(Fail::Login) => return fail("Google did not accept the login, please try again"),
                r => r?,
            };
            if refresh.is_empty() {
                return fail("Google's answer has no lasting login in it");
            }
            *self.token.lock().unwrap() = Some(token);
            self.keep_account(Account { refresh_token: refresh, ..a.clone() }).map_err(|e| Fail::Elsewhere(format!("The login could not be saved: {e}")))
        })
    }

    /// Reads from the Data API. What belongs to the user needs the login, for the rest the key will do.
    fn get(&self, what: &str, fields: &[(&str, &str)], login: bool) -> Result<Value, Fail> {
        let used: Vec<_> = fields.iter().filter(|f| !f.1.is_empty()).copied().collect();
        let url = format!("{}/{what}?{}", self.servers.api, api::form(&used));
        let key = self.key.lock().unwrap().clone();
        let login = login || key.is_empty();
        let mut tries = 0;
        loop {
            tries += 1;
            let r = self.http.get(&url);
            let r = if login { r.header("Authorization", format!("Bearer {}", self.access()?)) } else { r.header("X-Goog-Api-Key", &key) };
            let Ok(mut answer) = r.call() else { return fail("YouTube cannot be reached") };
            let status = answer.status();
            let v: Value = answer.body_mut().read_json().unwrap_or_default();
            if status.is_success() {
                return Ok(v);
            }
            if login && status.as_u16() == 401 && tries == 1 {
                *self.token.lock().unwrap() = None;
                continue;
            }
            let message = plain(text(&v, "/error/message"));
            return fail(match text(&v, "/error/errors/0/reason") {
                "quotaExceeded" | "rateLimitExceeded" => "Today's searches are used up. YouTube counts anew at midnight in California".into(),
                "accessNotConfigured" => "“YouTube Data API v3” is not switched on yet in your Google project".into(),
                "playlistNotFound" => "YouTube does not have this playlist, or it is private".into(),
                _ if message.contains("API key") => "Google does not accept this key".into(),
                _ => format!("YouTube says: {message} ({status})"),
            });
        }
    }

    /// The videos with these ids, in this order. Those that are gone or only play on YouTube are left out.
    fn videos(&self, ids: &[&str]) -> Result<Vec<Track>, Fail> {
        let mut found = Vec::new();
        for part in ids.chunks(50) {
            let v = self.get("videos", &[DETAILS, ("id", &part.join(","))], false)?;
            found.extend(list(&v, "/items").iter().filter_map(video));
        }
        Ok(ids.iter().filter_map(|id| found.iter().find(|t| split(&t.uri).1 == *id).cloned()).collect())
    }

    /// A part of a list. `at` is the `next` of the part before; for a mix, the videos in it.
    fn read(&self, key: &str, at: Option<&str>) -> Result<Batch, Fail> {
        const MOST: (&str, &str) = ("maxResults", "50");
        const SNIPPET: (&str, &str) = ("part", "snippet,contentDetails");
        let next = |v: &Value| Some(text(v, "/nextPageToken").to_owned()).filter(|t| !t.is_empty());
        let total = |v: &Value| v.pointer("/pageInfo/totalResults").and_then(Value::as_u64).unwrap_or(0) as usize;
        let page = ("pageToken", at.unwrap_or(""));
        let cards = |v: &Value, kind: &str, id: &str| -> Vec<Card> { list(v, "/items").iter().filter_map(|i| card(i, kind, text(i, id))).collect() };
        let (kind, id) = key.strip_prefix("youtube:").and_then(|k| k.split_once(':')).unwrap_or(("", ""));
        Ok(match (key, kind) {
            (POPULAR, _) => {
                let v = self.get("videos", &[DETAILS, ("chart", "mostPopular"), ("videoCategoryId", "10"), MOST, page], false)?;
                Batch { total: total(&v), next: next(&v), tracks: list(&v, "/items").iter().filter_map(video).collect(), ..Batch::default() }
            }
            (PLAYLISTS, _) => {
                let v = self.get("playlists", &[SNIPPET, ("mine", "true"), MOST, page], true)?;
                let mut cards = cards(&v, "playlist", "/id");
                if at.is_none() {
                    cards.insert(0, liked());
                }
                Batch { total: total(&v), next: next(&v), cards, ..Batch::default() }
            }
            (CHANNELS, _) => {
                let v = self.get("subscriptions", &[("part", "snippet"), ("mine", "true"), ("order", "alphabetical"), MOST, page], true)?;
                Batch { total: total(&v), next: next(&v), cards: cards(&v, "channel", "/snippet/resourceId/channelId"), ..Batch::default() }
            }
            (LIKED, _) => {
                let v = self.get("videos", &[DETAILS, ("myRating", "like"), MOST, page], true)?;
                let head = at.is_none().then(|| Card { total: total(&v) as u32, ..liked() });
                Batch { total: total(&v), next: next(&v), tracks: list(&v, "/items").iter().filter_map(video).collect(), head, ..Batch::default() }
            }
            // One search costs one of the 100 a day that Google gives each user; everything else next to nothing.
            // shortcut: only the first 50, because every further part would cost another search.
            (_, "find") => {
                let words = key.strip_prefix(FIND).unwrap_or(id);
                let v = self.get("search", &[("part", "snippet"), ("type", "video,playlist,channel"), MOST, ("q", words)], false)?;
                let ids: Vec<&str> = list(&v, "/items").iter().map(|i| text(i, "/id/videoId")).filter(|id| harmless(id)).collect();
                let tracks = self.videos(&ids)?;
                let mut found = cards(&v, "playlist", "/id/playlistId");
                found.extend(cards(&v, "channel", "/id/channelId"));
                // Only a search escapes its names.
                found.iter_mut().for_each(|c| (c.name, c.sub) = (plain(&c.name), plain(&c.sub)));
                Batch { total: tracks.len(), tracks, cards: found, ..Batch::default() }
            }
            (_, "mix") => {
                let mut ids = vec![id];
                ids.extend(at.unwrap_or("").split(',').filter(|i| harmless(i) && *i != id));
                ids.truncate(100);
                let tracks = self.videos(&ids)?;
                let head = tracks.first().map(mix);
                Batch { total: tracks.len(), tracks, head, ..Batch::default() }
            }
            (_, "channel") if at.is_none() => {
                let who = (if id.starts_with('@') { "forHandle" } else { "id" }, id);
                let v = self.get("channels", &[SNIPPET, who], false)?;
                let Some((c, head)) = list(&v, "/items").first().and_then(|c| Some((c, card(c, "channel", text(c, "/id"))?))) else {
                    return fail("YouTube does not have this channel");
                };
                let playlists = self.get("playlists", &[SNIPPET, ("channelId", text(c, "/id")), MOST], false)?;
                let uploads = text(c, "/contentDetails/relatedPlaylists/uploads");
                // Someone without videos has no such list.
                let b = if uploads.is_empty() { Batch::default() } else { self.playlist(uploads, "", false).unwrap_or_default() };
                Batch { head: Some(head), cards: cards(&playlists, "playlist", "/id"), next: b.next.map(|n| format!("{uploads} {n}")), ..b }
            }
            (_, "channel") => {
                let (uploads, token) = at.and_then(|a| a.split_once(' ')).unwrap_or(("", ""));
                let b = self.playlist(uploads, token, false)?;
                Batch { next: b.next.map(|n| format!("{uploads} {n}")), ..b }
            }
            _ => {
                let mine = self.logged_in();
                let head = if at.is_none() { cards(&self.get("playlists", &[SNIPPET, ("id", id)], mine)?, "playlist", "/id").pop() } else { None };
                Batch { head, ..self.playlist(id, page.1, mine)? }
            }
        })
    }

    fn playlist(&self, id: &str, page: &str, login: bool) -> Result<Batch, Fail> {
        let v = self.get("playlistItems", &[("part", "contentDetails"), ("playlistId", id), ("maxResults", "50"), ("pageToken", page)], login)?;
        let ids: Vec<&str> = list(&v, "/items").iter().map(|i| text(i, "/contentDetails/videoId")).filter(|i| harmless(i)).collect();
        let next = Some(text(&v, "/nextPageToken").to_owned()).filter(|t| !t.is_empty());
        Ok(Batch { total: v.pointer("/pageInfo/totalResults").and_then(Value::as_u64).unwrap_or(0) as usize, next, tracks: self.videos(&ids)?, ..Batch::default() })
    }
}

const DETAILS: (&str, &str) = ("part", "snippet,contentDetails,status");

fn liked() -> Card {
    Card { uri: LIKED.into(), name: "Liked videos".into(), sub: "YouTube".into(), ..Card::default() }
}

/// YouTube's endless list for a video.
fn mix(t: &Track) -> Card {
    Card { uri: format!("{MIX}{}", split(&t.uri).1), name: t.name.clone(), sub: format!("Mix · {}", names(&t.artists)), cover: t.cover.clone(), ..Card::default() }
}

/// Mixes for these songs, one for each channel.
fn mixes(tracks: &[Track]) -> Vec<Card> {
    let mut out: Vec<Card> = Vec::new();
    for t in tracks {
        let m = mix(t);
        if out.len() < 20 && !out.iter().any(|o| o.sub == m.sub) {
            out.push(m);
        }
    }
    out
}

/// The sizes called "high" have black bars.
fn pictures(v: &Value, sizes: &[(u32, &str)]) -> Cover {
    sizes.iter().map(|(w, n)| (*w, text(v, &format!("/snippet/thumbnails/{n}/url")).to_owned())).filter(|c| !c.1.is_empty()).collect()
}

/// A playlist or channel.
fn card(v: &Value, kind: &str, id: &str) -> Option<Card> {
    let channel = kind == "channel";
    (harmless(id) && !text(v, "/snippet/title").is_empty()).then(|| Card {
        uri: format!("youtube:{kind}:{id}"),
        name: text(v, "/snippet/title").into(),
        sub: if channel { "Channel".into() } else { text(v, "/snippet/channelTitle").into() },
        cover: pictures(v, if channel { &[(88, "default"), (240, "medium"), (800, "high")] } else { &[(320, "medium"), (1280, "maxres")] }),
        total: v.pointer("/contentDetails/itemCount").and_then(Value::as_u64).unwrap_or(0) as u32,
        ..Card::default()
    })
}

/// `None` for videos that only play on YouTube itself.
fn video(v: &Value) -> Option<Track> {
    let (id, name) = (text(v, "/id"), text(v, "/snippet/title"));
    // The id goes into a script.
    if !harmless(id) || name.is_empty() || v.pointer("/status/embeddable") == Some(&Value::Bool(false)) {
        return None;
    }
    let channel = text(v, "/snippet/channelId");
    Some(Track {
        uri: format!("youtube:video:{id}"),
        name: name.into(),
        artists: vec![Link { name: text(v, "/snippet/channelTitle").into(), uri: if harmless(channel) { format!("youtube:channel:{channel}") } else { String::new() } }],
        cover: pictures(v, &[(320, "medium"), (1280, "maxres")]),
        ms: length(text(v, "/contentDetails/duration")),
        ..Track::default()
    })
}

/// "PT1H2M3S" in milliseconds. Live ones have none.
fn length(s: &str) -> u32 {
    let (mut all, mut n) = (0u32, 0u32);
    for c in s.chars() {
        if let Some(d) = c.to_digit(10) {
            n = n.saturating_mul(10).saturating_add(d);
            continue;
        }
        let unit = match c {
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => 0,
        };
        all = all.saturating_add(n.saturating_mul(unit));
        n = 0;
    }
    all.saturating_mul(1000)
}

/// What the pages need.
pub struct Tube {
    google: Arc<Google>,
    ask: Sender<(String, Option<String>)>,
    /// The fields for the key, and for the login.
    new_key: String,
    new_id: String,
    new_secret: String,
    /// The browser shows Google's login.
    pub waiting: bool,
    tab: usize,
}

impl Tube {
    pub fn new(google: Google, out: Outbox) -> Tube {
        let google = Arc::new(google);
        let (ask, rx) = channel::<(String, Option<String>)>();
        let g = google.clone();
        std::thread::spawn(move || {
            while let Ok((key, at)) = rx.recv() {
                let result = g.read(&key, at.as_deref());
                out.send(Msg::List { first: at.is_none() || key.starts_with(MIX), key, result });
            }
        });
        let a = google.account.lock().unwrap().clone();
        Tube { google, ask, new_key: String::new(), new_id: a.client_id, new_secret: a.client_secret, waiting: false, tab: 0 }
    }

    pub fn ask(&self, key: &str, at: Option<String>) {
        let _ = self.ask.send((key.into(), at));
    }
}

impl Tube {
    /// Whether YouTube can be searched.
    pub fn usable(&self) -> bool {
        self.google.usable()
    }
}

impl Tonearm {
    /// Plays a video and then what YouTube thinks goes with it. The player on the page knows that list.
    pub fn play_mix(&mut self, uri: &str) {
        let id = split(uri).1.to_owned();
        let song = format!("youtube:video:{id}");
        let known = self.lists.values().flat_map(|l| &l.tracks).find(|t| t.uri == song).cloned();
        let track = known.unwrap_or(Track { uri: song, name: "YouTube mix".into(), ..Track::default() });
        let l = self.lists.entry(uri.into()).or_default();
        (l.loading, l.error, l.head) = (true, None, Some(mix(&track)));
        if l.tracks.is_empty() {
            l.tracks = vec![track];
        }
        self.play_list(Site::YouTube, uri, 0, format!("mix('{id}')"));
    }

    pub fn mix_known(&mut self, id: &str, ids: Vec<String>) {
        if ids.is_empty() {
            self.out().send(Msg::Error("YouTube has no mix for this video".into()));
        }
        self.tube.ask(&format!("{MIX}{id}"), Some(ids.join(",")));
    }

    pub fn tube_page(&mut self, ui: &mut Ui) {
        ui.heading("YouTube");
        if !self.tube.google.usable() {
            return self.key_steps(ui);
        }
        let mine = self.tube.google.logged_in();
        ui.add(Segmented::new(&mut self.tube.tab, &["For you", "Playlists", "Channels", "Liked videos"]).fit());
        ui.space(2.0);
        let has = |s: &Tonearm, key: &str| s.lists.get(key).is_some_and(|l| !l.tracks.is_empty());
        match self.tube.tab {
            0 => {
                self.want(POPULAR);
                if mine {
                    self.want(LIKED);
                    self.want(PLAYLISTS);
                }
                let waiting = mine && self.lists[LIKED].empty_yet();
                let (key, title) = if waiting || mine && has(self, LIKED) { (LIKED, "Mixes from what you like") } else { (POPULAR, "Mixes from popular songs") };
                let cards = mixes(&self.lists[key].tracks);
                self.shelf(ui, "yt-mixes", title, key, &cards);
                if mine {
                    let cards: Vec<Card> = self.lists[PLAYLISTS].cards.iter().take(30).cloned().collect();
                    self.shelf(ui, "yt-playlists", "Your playlists", PLAYLISTS, &cards);
                } else {
                    self.login_steps(ui);
                }
                ui.space(6.0);
                ui.subheading("Popular music");
                self.site_songs(ui, Site::YouTube, POPULAR);
            }
            _ if !mine => self.login_steps(ui),
            1 => {
                self.want(PLAYLISTS);
                let e = ui.add(TextEdit::new(&mut self.filter).hint("Filter").width(180.0));
                self.typing |= e.focused;
                self.grid(ui, PLAYLISTS);
            }
            2 => {
                self.want(CHANNELS);
                let e = ui.add(TextEdit::new(&mut self.filter).hint("Filter").width(180.0));
                self.typing |= e.focused;
                self.grid(ui, CHANNELS);
            }
            _ => {
                self.want(LIKED);
                self.site_songs(ui, Site::YouTube, LIKED);
            }
        }
        self.source(ui, Site::YouTube);
        ui.horizontal(|ui| {
            if ui.link("Change key").clicked {
                self.keep_key("");
            }
            if mine && ui.link("Log out of Google").clicked {
                self.tube.google.log_out();
                self.forget_tube(true);
            }
        });
    }

    /// Google gives everyone a key of their own, which the user fetches once.
    fn key_steps(&mut self, ui: &mut Ui) {
        ui.secondary("To search YouTube, Tonearm needs a key from Google. It is free, needs no card, and you do this once.");
        ui.card(|ui| {
            ui.spacing = 8.0;
            step(ui, "1.  Make a", "Google project", "https://console.cloud.google.com/projectcreate", "with any name.");
            step(ui, "2.  Switch on", "YouTube Data API v3", "https://console.cloud.google.com/apis/library/youtube.googleapis.com", "for it: “Enable”.");
            step(ui, "3.  Under", "Credentials", "https://console.cloud.google.com/apis/credentials", "press “Create credentials”, “API key”.");
            ui.label("4.  If Google asks what the key may be used for, pick “YouTube Data API v3”. Then paste it here:");
            ui.horizontal(|ui| {
                let e = ui.add(TextEdit::new(&mut self.tube.new_key).hint("YouTube key").password().width(330.0));
                self.typing |= e.focused;
                let key = self.tube.new_key.trim().to_owned();
                let good = key.len() >= 20 && key.bytes().all(|b| b.is_ascii_graphic());
                let mut done = entered(ui, &e) && good;
                ui.add_enabled(good, |ui| done |= ui.prominent_button("Save key").clicked);
                if done {
                    self.keep_key(&key);
                }
            });
            ui.caption("The key is encrypted by Windows and only sent to Google. It allows 100 searches a day.");
        });
    }

    /// The user's own lists need more than a key.
    fn login_steps(&mut self, ui: &mut Ui) {
        ui.space(6.0);
        ui.subheading("Your playlists, likes and channels");
        ui.card(|ui| {
            ui.spacing = 8.0;
            ui.label("For these, Google has to know you. In the project your key is from, once:");
            step(ui, "1.  Open", "Google Auth Platform", "https://console.cloud.google.com/auth/overview", "and press “Get started”. Any name, your email, audience “External”.");
            step(ui, "2.  Under", "Audience", "https://console.cloud.google.com/auth/audience", "press “Publish app”. Otherwise you have to log in again every week.");
            step(ui, "3.  Make a", "client", "https://console.cloud.google.com/auth/clients/create", "of the type “Desktop app” and paste what you get:");
            ui.horizontal(|ui| {
                let e = ui.add(TextEdit::new(&mut self.tube.new_id).hint("Client ID").width(300.0));
                self.typing |= e.focused;
                let e = ui.add(TextEdit::new(&mut self.tube.new_secret).hint("Client secret").password().width(200.0));
                self.typing |= e.focused;
                let good = |s: &str| s.len() >= 10 && s.bytes().all(|b| b.is_ascii_graphic());
                let ready = good(self.tube.new_id.trim()) && good(self.tube.new_secret.trim());
                let name = if self.tube.waiting { "Open again" } else { "Log in" };
                ui.add_enabled(ready, |ui| if ui.prominent_button(name).clicked { self.login_google() });
            });
            ui.caption(if self.tube.waiting {
                "Waiting for you in the browser. Google warns about an app it has not checked: that is your own one, so “Advanced”, then “Go to…”."
            } else {
                "Tonearm may only read. The login is encrypted by Windows and only sent to Google."
            });
        });
    }

    fn login_google(&mut self) {
        self.tube.waiting = true;
        let (g, out) = (self.tube.google.clone(), self.outbox());
        let (id, secret) = (self.tube.new_id.trim().to_owned(), self.tube.new_secret.trim().to_owned());
        std::thread::spawn(move || {
            let result = g.login(&id, &secret, &|url| out.send(Msg::Open(url)));
            out.send(Msg::Google(result.map_err(|e| match e {
                Fail::Other(_, e) => e,
                e => e.to_string(),
            })));
        });
    }

    /// Lists that a new key or login may read. With `all`, also what belongs to the old login.
    pub fn forget_tube(&mut self, all: bool) {
        let own = [PLAYLISTS, CHANNELS, LIKED];
        self.lists.retain(|k, l| Site::of(k) != Some(Site::YouTube) || l.error.is_none() && !(all && own.contains(&k.as_str())));
    }

    fn keep_key(&mut self, key: &str) {
        if let Err(e) = self.tube.google.keep_key(key) {
            self.out().send(Msg::Error(format!("The key could not be saved: {e}")));
        }
        self.tube.new_key.clear();
        self.forget_tube(false);
    }
}

fn step(ui: &mut Ui, before: &str, link: &str, url: &str, after: &str) {
    ui.horizontal(|ui| {
        ui.label(before);
        ui.hyperlink(link, url);
        ui.label(after);
    });
}

/// Both logins use the same port, so this runs after Spotify's.
#[cfg(test)]
pub fn login_test(demo: &crate::demo::Demo, visit: &dyn Fn(&str) -> String) {
    let dir = std::env::temp_dir().join(format!("tonearm-google-{}", std::process::id()));
    let g = Arc::new(Google::new(&dir, Servers::demo(&demo.base), false));
    assert!(!g.usable() && g.read(LIKED, None).unwrap_err().to_string().contains("Log in"));
    let (tx, rx) = channel();
    let other = g.clone();
    let wait = std::thread::spawn(move || other.login("my-client", "my-secret", &|url| tx.send(url).unwrap()));
    let url = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(url.contains("youtube.readonly") && url.contains("access_type=offline") && url.contains("code_challenge=") && !url.contains("secret"), "{url}");
    let state = url.split("state=").nth(1).unwrap().split('&').next().unwrap();
    assert!(visit(&format!("/callback?code=good&state={state}")).contains("You are logged in"));
    wait.join().unwrap().unwrap();
    // A new start only needs the saved login, and no key.
    let g = Google::new(&dir, Servers::demo(&demo.base), false);
    assert_eq!(g.read(LIKED, None).unwrap().tracks.len(), 10);
    assert_eq!(g.read(CHANNELS, None).unwrap().cards[0].uri, "youtube:channel:UCdemo0");
    // One that Google has ended is forgotten, but not the client.
    g.keep_account(Account { client_id: "my-client".into(), client_secret: "my-secret".into(), refresh_token: "revoked".into() }).unwrap();
    *g.token.lock().unwrap() = None;
    assert!(g.read(LIKED, None).unwrap_err().to_string().contains("log in again"));
    assert!(!g.logged_in() && g.account.lock().unwrap().client_id == "my-client");
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn videos_are_read() {
        assert_eq!(["PT3M7S", "PT1H0M2S", "P1DT1S", "P0D", "", "PT99999999999H"].map(length), [187_000, 3_602_000, 86_401_000, 0, 0, u32::MAX]);
        let v = json!({"id": "a-B_1", "snippet": {"title": "One & two", "channelTitle": "Someone", "channelId": "UC1", "thumbnails": {"high": {"url": "bars"}, "medium": {"url": "wide"}}},
            "contentDetails": {"duration": "PT10S"}, "status": {"embeddable": true}});
        let t = video(&v).unwrap();
        assert_eq!((t.uri.as_str(), t.name.as_str(), t.artists[0].uri.as_str(), t.ms), ("youtube:video:a-B_1", "One & two", "youtube:channel:UC1", 10_000));
        assert_eq!(t.cover, [(320, "wide".to_owned())]);
        let with = |path: &str, new: Value| { let mut v = v.clone(); *v.pointer_mut(path).unwrap() = new; video(&v) };
        assert_eq!(with("/status/embeddable", json!(false)), None);
        assert_eq!(with("/id", json!("x');alert('")), None, "nothing but an id may get into the script");
        // One mix for each channel.
        let other = Track { artists: vec![Link { name: "Else".into(), uri: String::new() }], ..t.clone() };
        assert_eq!(mixes(&[t.clone(), t, other]).iter().map(|m| m.sub.as_str()).collect::<Vec<_>>(), ["Mix · Someone", "Mix · Else"]);
    }
}
