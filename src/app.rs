//! The state of the app and everything that happens without drawing.

use crate::api::{self, Batch, Fail, Job, Web};
use crate::covers::Covers;
use crate::lyrics::{self, Lyrics};
use crate::model::{DJ, is_talk, Card, Track, from_address, split};
use crate::player::{self, Cmd, Config, Now, Phase, Repeat};
use crate::settings::{self, Settings};
use crate::menu::{Menu, SLEEP};
use crate::update::{self, News};
use crate::cloud::{self, Cloud};
use crate::deck::{Deck, Place, Site};
use crate::liked;
use crate::mixed::Mixed;
use crate::searches::{self, Search};
use crate::tube::{Google, MIX, Servers, Tube};
use crate::{Msg, Outbox, covers, demo, tray};
use rust_glass::context::HostCommand;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use rust_glass::winit;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

/// Lists older than this are read again when their page is opened.
const FRESH: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    Search,
    Library,
    Liked,
    Recents,
    Queue,
    Playing,
    Lyrics,
    Settings,
    Setup,
    /// The first page of another site.
    Site(Site),
    /// An album, artist, playlist or song by its address.
    Item(String),
}

impl Route {
    pub fn named(id: &str) -> Route {
        match id {
            "search" => Route::Search,
            "library" => Route::Library,
            "liked" => Route::Liked,
            "recents" => Route::Recents,
            "queue" => Route::Queue,
            id => Site::of(id).map_or(Route::Home, Route::Site),
        }
    }
}

/// A list, as far as it has been read.
#[derive(Default)]
pub struct List {
    pub head: Option<Card>,
    pub tracks: Vec<Track>,
    pub cards: Vec<Card>,
    pub total: usize,
    next: Option<String>,
    pub loading: bool,
    pub error: Option<String>,
    pub read: Option<Instant>,
}

impl List {
    /// Nothing to show yet, but it is on the way.
    pub fn empty_yet(&self) -> bool {
        self.read.is_none() && self.error.is_none()
    }

    pub fn has_more(&self) -> bool {
        self.next.is_some()
    }
}

#[derive(Default)]
pub struct SetupForm {
    pub client_id: String,
    pub key: String,
    pub agreed: bool,
    pub waiting: bool,
}

pub struct Tonearm {
    pub dir: PathBuf,
    pub demo: bool,
    jobs: Sender<Job>,
    player: Sender<Cmd>,
    rx: Receiver<Msg>,
    out: Outbox,
    pub covers: Covers,

    pub settings: Settings,
    written: Settings,
    /// When the settings last differed from the file, to save them shortly after.
    edited: Option<Instant>,
    file_time: Option<SystemTime>,
    pub look: Option<settings::Look>,

    pub me: Option<Card>,
    pub logged_in: bool,
    pub lists: HashMap<String, List>,
    pub hearts: HashMap<String, bool>,
    /// Liked songs of other sites.
    pub liked: Vec<Track>,
    /// A list from several sites that is playing.
    pub mixed: Option<Mixed>,
    /// The last searches, newest first.
    pub searches: Vec<Search>,
    /// When the words in the search field were typed, until YouTube and SoundCloud were asked too.
    pub settled: Option<Instant>,
    /// Whether the search field has the keyboard.
    pub in_search: bool,
    /// Lyrics of one song, by its address.
    pub lyrics: (String, Lyrics),
    ask_lyrics: Sender<Track>,
    /// When the user last moved the lyrics, which then stop following the song for a while.
    pub reading: Option<Instant>,
    asked: HashSet<String>,
    unknown: Vec<String>,
    asking: bool,

    pub now: Now,
    pub phase: Phase,
    /// Values the user is setting right now; the player's reports follow a moment later.
    pub seeking: Option<f32>,
    pub volume: Option<(f32, Instant)>,
    volume_sent: Instant,
    loud: u8,

    pub route: Route,
    back: Vec<Route>,
    forward: Vec<Route>,
    pub query: String,
    pub words: String,
    typed: Option<Instant>,
    pub focus_search: bool,
    /// A text field has the keyboard.
    pub typing: bool,
    pub library_tab: usize,
    pub search_tab: usize,
    pub filter: String,
    pub setup: SetupForm,
    pub creating: Option<String>,
    pub theme_name: String,
    pub window: Option<Arc<winit::window::Window>>,

    /// What plays from other sites, in the order of [`Site`].
    pub decks: [Deck; 2],
    /// Which of them was heard last, so that the buttons are for it. `None` for Spotify.
    pub last: Option<Site>,
    /// Play this list of theirs once it has been read.
    pub start: Option<String>,
    pub tube: Tube,
    pub cloud: Cloud,
    pub menu: Menu,
    pub update: News,
    ask_update: Option<Sender<()>>,
    /// Windows starts Tonearm.
    pub autostart: bool,
    /// When the music stops, and which choice that was.
    pub sleep: Option<Instant>,
    pub sleep_choice: usize,
    /// Play the liked songs once they have been read.
    pub play_liked: bool,
    /// Go on with the music after a restart.
    pub resume: bool,
    /// No music since then.
    pub quiet: Option<Instant>,
    pub quitting: bool,
    tip: String,
}

impl Tonearm {
    pub fn new(dir: PathBuf, fake: Option<demo::Demo>) -> Tonearm {
        let (tx, rx) = channel();
        let out = Outbox { tx, waker: Arc::new(OnceLock::new()) };
        let (settings, broken) = Settings::load(&dir.join("settings.toml"));
        if let Some(e) = broken {
            out.send(Msg::Error(format!("settings.toml has a mistake, so the standard settings are used. {e}")));
        }
        let (api_base, accounts) = match &fake {
            Some(d) => (d.base.clone(), d.base.clone()),
            None => ("https://api.spotify.com/v1".into(), "https://accounts.spotify.com".into()),
        };
        let web = Arc::new(Web::new(dir.clone(), &api_base, &accounts));
        let config = config(&settings);
        let player = player::start(dir.join("soloist"), config, fake.as_ref().map(|d| d.player_port), out.clone());
        let jobs = api::start(web.clone(), out.clone(), player.clone());
        let server = fake.as_ref().map_or(lyrics::SERVER.into(), |d| d.base.clone());
        let ask_lyrics = lyrics::start(server, dir.join("lyrics"), out.clone());
        let pictures = dir.join("covers");
        let covers = Covers::new(pictures.clone(), out.clone(), false);
        let file = dir.join("settings.toml");
        let watch = out.clone();
        std::thread::spawn(move || {
            covers::tidy(&pictures, 4000);
            let time = || std::fs::metadata(&file).and_then(|m| m.modified()).ok();
            let mut last = time();
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let now = time();
                if now != last {
                    last = now;
                    watch.send(Msg::SettingsFile(now));
                }
            }
        });
        let decks = Site::ALL.map(|s| Deck::new(s, &dir, settings.playback.volume, out.clone()));
        let tube = Tube::new(Google::new(&dir, fake.as_ref().map_or_else(Servers::google, |d| Servers::demo(&d.base)), fake.is_some()), out.clone());
        let cloud = Cloud::new(fake.as_ref().map_or(cloud::SERVER.into(), |d| format!("{}/oembed", d.base)), out.clone());
        let logged_in = web.logged_in();
        let route = if logged_in { Route::named(&settings.layout.start) } else { Route::Setup };
        let mut app = Tonearm {
            setup: SetupForm { client_id: web.client_id(), ..SetupForm::default() },
            demo: fake.is_some(),
            jobs,
            player,
            rx,
            out,
            covers,
            written: settings.clone(),
            edited: None,
            file_time: None,
            look: None,
            me: None,
            logged_in,
            lists: HashMap::new(),
            hearts: HashMap::new(),
            liked: liked::load(&dir).unwrap_or_default(),
            mixed: None,
            searches: searches::load(&dir),
            settled: None,
            in_search: false,
            lyrics: (String::new(), Lyrics::Loading),
            ask_lyrics,
            reading: None,
            asked: HashSet::new(),
            unknown: Vec::new(),
            asking: false,
            now: Now::default(),
            phase: Phase::Starting,
            seeking: None,
            volume: None,
            volume_sent: Instant::now(),
            loud: settings.playback.volume.max(10),
            route: route.clone(),
            back: Vec::new(),
            forward: Vec::new(),
            query: String::new(),
            words: String::new(),
            typed: None,
            focus_search: false,
            typing: false,
            library_tab: 0,
            search_tab: 0,
            filter: String::new(),
            creating: None,
            theme_name: String::new(),
            window: None,
            decks,
            last: None,
            start: None,
            tube,
            cloud,
            menu: Menu::default(),
            update: News::Current,
            ask_update: None,
            autostart: fake.is_none() && tray::autostart(),
            sleep: None,
            sleep_choice: 0,
            play_liked: false,
            resume: false,
            quiet: Some(Instant::now()),
            quitting: false,
            tip: String::new(),
            dir,
            settings,
        };
        if logged_in {
            app.begin();
        }
        app
    }

    /// Reads what the sidebar and the start page need.
    fn begin(&mut self) {
        self.job(Job::Me);
        for key in ["playlists", "artists", "albums"] {
            self.want(key);
        }
        self.open_lists();
    }

    pub fn job(&self, j: Job) {
        let _ = self.jobs.send(j);
    }

    // ----- lists -----

    /// Reads the list `key` if that has not been done.
    pub fn want(&mut self, key: &str) {
        let l = self.lists.entry(key.into()).or_default();
        if !l.loading && l.read.is_none() && l.error.is_none() {
            l.loading = true;
            self.ask_list(key);
        }
    }

    fn ask_list(&mut self, key: &str) {
        match Site::of(key) {
            None => self.job(Job::List { key: key.into(), at: None }),
            Some(Site::SoundCloud) => self.read_sounds(key),
            Some(Site::YouTube) if key.starts_with(MIX) => self.play_mix(key),
            Some(Site::YouTube) => self.tube.ask(key, None),
        }
    }

    pub fn reload(&mut self, key: &str) {
        let l = self.lists.entry(key.into()).or_default();
        if !l.loading {
            l.loading = true;
            l.error = None;
            self.ask_list(key);
        }
    }

    /// Reads the next part, for a list that is scrolled to its end.
    pub fn more(&mut self, key: &str) {
        if let Some(l) = self.lists.get_mut(key)
            && !l.loading
            && l.error.is_none()
            && let Some(at) = l.next.clone()
        {
            l.loading = true;
            match Site::of(key) {
                Some(_) => self.tube.ask(key, Some(at)),
                None => self.job(Job::List { key: key.into(), at: Some(at) }),
            }
        }
    }

    pub fn arrived(&mut self, key: String, first: bool, result: Result<Batch, Fail>) {
        let l = self.lists.entry(key.clone()).or_default();
        l.loading = false;
        match result {
            Ok(b) => {
                if first {
                    (l.tracks, l.cards) = (b.tracks, b.cards);
                    // SoundCloud tells the name by itself.
                    l.head = b.head.or(l.head.take());
                } else {
                    l.tracks.extend(b.tracks);
                    l.cards.extend(b.cards);
                }
                (l.total, l.next, l.read, l.error) = (b.total, b.next, Some(Instant::now()), None);
                if key == "liked" {
                    let uris: Vec<String> = l.tracks.iter().map(|t| t.uri.clone()).collect();
                    self.hearts.extend(uris.into_iter().map(|u| (u, true)));
                }
                // An artist's songs are found by name, which comes with this answer.
                if let Some(name) = l.head.as_ref().filter(|h| h.uri.starts_with("spotify:artist:")).map(|h| h.name.clone()) {
                    self.want(&format!("songs-by:{name}"));
                }
            }
            Err(Fail::Login) => self.logged_out(),
            Err(e) => l.error = Some(e.to_string()),
        }
        if key == "liked" {
            self.merge_liked();
            if std::mem::take(&mut self.play_liked) {
                self.play_uri("liked");
            }
        }
        self.sounds_found(&key);
        if self.of_search(&key) {
            self.note_songs();
        }
        self.site_list(&key);
    }

    /// The lists a page shows.
    fn lists_of(&self, route: &Route) -> Vec<String> {
        let many = |k: &[&str]| k.iter().map(|k| (*k).to_owned()).collect();
        match route {
            Route::Home => many(&["recents", "top-artists", "top-tracks", "playlists", "albums"]),
            Route::Library => many(&["playlists", "artists", "albums"]),
            Route::Liked => many(&["liked"]),
            Route::Recents => many(&["recents"]),
            // The player makes a mix anew each time.
            Route::Item(uri) if uri.starts_with(MIX) => vec![],
            Route::Item(uri) if Site::of(uri).is_some() => vec![uri.clone()],
            Route::Item(uri) => {
                let (kind, id) = split(uri);
                let mut keys = vec![format!("{kind}:{id}")];
                if kind == "artist" {
                    keys.extend([format!("releases:album:{id}"), format!("releases:single:{id}")]);
                }
                keys
            }
            _ => vec![],
        }
    }

    fn open_lists(&mut self) {
        for key in self.lists_of(&self.route.clone()) {
            let old = self.lists.get(&key).is_some_and(|l| l.error.is_some() || l.read.is_some_and(|r| r.elapsed() > FRESH));
            if old { self.reload(&key) } else { self.want(&key) }
        }
    }

    // ----- moving around -----

    pub fn open(&mut self, route: Route) {
        self.uncover();
        if route != self.route {
            self.back.push(std::mem::replace(&mut self.route, route));
            self.forward.clear();
        }
        if self.logged_in {
            self.open_lists();
        }
    }

    pub fn open_uri(&mut self, uri: &str) {
        if !uri.is_empty() {
            self.open(Route::Item(uri.into()));
        }
    }

    pub fn can_go(&self, back: bool) -> bool {
        !if back { &self.back } else { &self.forward }.is_empty()
    }

    pub fn go(&mut self, back: bool) {
        self.uncover();
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        if let Some(r) = from.pop() {
            to.push(std::mem::replace(&mut self.route, r));
        }
        if self.logged_in {
            self.open_lists();
        }
    }

    /// The search field changed. With `now`, do not wait for more letters.
    pub fn search(&mut self, now: bool) {
        let time = if now { Instant::now() - Duration::from_secs(2) } else { Instant::now() };
        (self.typed, self.settled) = (Some(time), Some(time));
    }

    /// Every search uses up a bit of the user's allowance, so it waits for a pause in typing.
    fn search_when_ready(&mut self, ctx: &mut Context) {
        let Some(typed) = self.typed else { return self.sites_when_ready(ctx) };
        let wait = Duration::from_millis(500);
        if typed.elapsed() < wait {
            ctx.request_repaint_after(wait - typed.elapsed());
            return;
        }
        self.typed = None;
        // Looks after the other sites once these words are the ones shown.
        ctx.request_repaint();
        let words = self.query.split_whitespace().collect::<Vec<_>>().join(" ");
        if let Some(uri) = from_address(&words) {
            self.query.clear();
            match uri.strip_prefix("soundcloud:short:") {
                Some(code) => self.cloud.short(code),
                None => self.open_uri(&uri),
            }
        } else if let Some(site) = self.site_here() {
            match site {
                _ if words.is_empty() => {}
                Site::YouTube => self.open_uri(&format!("{}{words}", crate::tube::FIND)),
                Site::SoundCloud => self.find_sounds(&words),
            }
        } else if words != self.words || self.route != Route::Search {
            self.words = words;
            if !self.words.is_empty() {
                self.want(&format!("find:{}", self.words));
                self.open(Route::Search);
            }
        }
    }

    // ----- hearts -----

    /// Whether this is in the library, `None` while not known.
    pub fn heart(&mut self, uri: &str) -> Option<bool> {
        let known = self.liked_here(uri).or(self.hearts.get(uri).copied());
        if known.is_none() && uri.starts_with("spotify:") && !is_talk(uri) && self.asked.insert(uri.into()) {
            self.unknown.push(uri.into());
        }
        known
    }

    fn ask_hearts(&mut self) {
        if !self.asking && !self.unknown.is_empty() && self.logged_in {
            self.asking = true;
            let n = self.unknown.len().min(40);
            let part = self.unknown.drain(..n).collect();
            self.job(Job::Saved(part));
        }
    }

    pub fn set_heart(&mut self, uri: &str, on: bool) {
        if self.liked_here(uri).is_some() {
            return self.like(uri, on);
        }
        self.hearts.insert(uri.into(), on);
        self.job(Job::Save { uri: uri.into(), on });
    }

    // ----- lyrics -----

    /// Looks for the lyrics of this song. Returns whether that is another song than before.
    pub fn want_lyrics(&mut self, t: &Track) -> bool {
        // The player reports a new song before it knows its name.
        if self.lyrics.0 == t.uri || t.name.is_empty() || t.artists.is_empty() {
            return false;
        }
        self.lyrics = (t.uri.clone(), Lyrics::Loading);
        self.reading = None;
        let _ = self.ask_lyrics.send(t.clone());
        true
    }

    // ----- playing -----

    pub fn send(&self, c: Cmd) {
        let _ = self.player.send(c);
    }

    pub fn ready(&self) -> bool {
        self.phase == Phase::Running && self.now.paired
    }

    /// Opens the setup page if nothing can be played yet.
    pub fn check_ready(&mut self) -> bool {
        if !self.ready() {
            self.out.send(Msg::Toast("The player needs one more step first".into()));
            self.open(Route::Setup);
        }
        self.ready()
    }

    /// Starts Spotify's DJ, or takes it to another kind of music.
    pub fn dj(&mut self) {
        if self.now.context.uri != DJ {
            return self.play_uri(DJ);
        }
        // The player has no command for it, so the way there is past the rest of this block.
        // shortcut: songs the user has queued are skipped too, until the player gets a command.
        for _ in 0..self.now.until_talk() {
            self.send(Cmd::Next);
        }
        if !self.now.playing() {
            self.send(Cmd::Play(None));
        }
    }

    /// Plays an album, artist, playlist or song from the start.
    pub fn play_uri(&mut self, uri: &str) {
        if let Some(site) = Site::of(uri) {
            return self.play_item(site, uri);
        }
        if self.check_ready() {
            if uri == "liked" {
                if self.lists.get("liked").is_none_or(|l| l.empty_yet()) {
                    // It starts when it is here.
                    self.play_liked = true;
                    return self.want("liked");
                }
                self.play_from("liked", None);
            } else {
                self.mixed = None;
                self.send(Cmd::Play(Some(uri.into())));
            }
        }
    }

    /// Plays the list `key` from this song on.
    pub fn play_from(&mut self, key: &str, track: Option<&str>) {
        if key == "liked" && !self.liked.is_empty() {
            return self.play_liked_from(track);
        }
        if !self.check_ready() {
            return;
        }
        let Some(l) = self.lists.get(key) else { return };
        let context = l.head.as_ref().map(|h| h.uri.clone()).unwrap_or_default();
        let first = track.and_then(|t| l.tracks.iter().position(|o| o.uri == t)).unwrap_or(0);
        // A list without an address of its own is handed over song by song.
        let uris: Vec<String> = l.tracks.iter().skip(first).take(100).map(|t| t.uri.clone()).collect();
        let Some(start) = track.map(str::to_owned).or(uris.first().cloned()) else { return };
        self.mixed = None;
        self.job(Job::Play { context, uris, start, device: self.settings.playback.device.clone() });
    }

    pub fn play_pause(&mut self) {
        if self.now.playing() {
            self.send(Cmd::Pause);
        } else if self.check_ready() {
            if self.now.track.is_none() {
                self.play_from("liked", None);
            } else {
                self.send(Cmd::Play(None));
            }
        }
    }

    pub fn next_repeat(&mut self) {
        self.send(Cmd::Repeat(match self.now.repeat {
            Repeat::Off => Repeat::List,
            Repeat::List => Repeat::Song,
            Repeat::Song => Repeat::Off,
        }));
    }

    pub fn set_volume(&mut self, v: f32, done: bool) {
        self.volume = Some((v, Instant::now()));
        if done || self.volume_sent.elapsed() > Duration::from_millis(80) {
            self.volume_sent = Instant::now();
            self.bar(Cmd::Volume(v.round() as u8));
        }
    }

    pub fn shown_volume(&self) -> f32 {
        match self.volume {
            Some((v, at)) if at.elapsed() < Duration::from_secs(1) => v,
            _ => self.current().volume as f32,
        }
    }

    pub fn mute(&mut self) {
        let v = self.shown_volume();
        if v > 0.0 {
            self.loud = v as u8;
            self.set_volume(0.0, true);
        } else {
            self.set_volume(self.loud as f32, true);
        }
    }

    pub fn restart_player(&self) {
        self.send(Cmd::Restart(config(&self.settings)));
    }

    // ----- tray, updates, end -----

    /// Starts looking for new versions. Not in the demo and the tests.
    pub fn look_after_updates(&mut self) {
        if !self.demo {
            update::AUTO.store(self.settings.system.auto_update, Relaxed);
            self.ask_update = Some(update::start(self.dir.join("soloist"), self.out.clone()));
        }
    }

    pub fn look_for_updates(&mut self) {
        if let Some(ask) = &self.ask_update {
            self.update = News::Checking;
            let _ = ask.send(());
        }
    }

    fn news(&mut self, ctx: &mut Context, n: News) {
        self.update = n;
        // A restart must not get in the way: only without music, and not under the user's eyes.
        let quiet = !self.decks.iter().any(|d| d.now.playing()) && self.quiet.is_some_and(|q| q.elapsed() > Duration::from_secs(60));
        if !self.settings.system.auto_update || !quiet || self.menu.open {
            return;
        }
        match self.update {
            News::Player => self.use_new_player(),
            News::App if self.hidden() => self.restart(ctx),
            _ => {}
        }
    }

    pub fn use_new_player(&mut self) {
        self.update = News::Current;
        self.restart_player();
    }

    pub fn hidden(&self) -> bool {
        self.window.as_ref().is_some_and(|w| w.is_visible() == Some(false))
    }

    /// Ends this Tonearm and starts it again, which may be a new version.
    pub fn restart(&mut self, ctx: &mut Context) {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap_or_default());
        c.arg("--restart");
        for (on, name) in [(self.demo, "--demo"), (self.hidden(), "--tray"), (self.now.playing() && self.now.active, "--resume")] {
            if on {
                c.arg(name);
            }
        }
        match c.spawn() {
            Ok(_) => self.quit(ctx),
            Err(e) => self.out.send(Msg::Error(format!("Tonearm could not start again: {e}"))),
        }
    }

    pub fn quit(&mut self, ctx: &mut Context) {
        self.quitting = true;
        ctx.host_commands.extend([HostCommand::Flyout(None), HostCommand::Close]);
    }

    /// Whether closing the window ends the app.
    pub fn may_close(&mut self, ctx: &mut Context) -> bool {
        if self.quitting || !self.settings.system.stay || !tray::shown() {
            self.decks.iter_mut().for_each(|d| d.view.close());
            return true;
        }
        self.to_tray(ctx);
        false
    }

    pub fn to_tray(&mut self, ctx: &mut Context) {
        // YouTube does not allow a video to play where nobody sees it.
        if !self.deck(Site::YouTube).view.popped() {
            self.pause_site(Site::YouTube);
        }
        ctx.hide_window();
    }

    pub fn set_autostart(&mut self, on: bool) {
        match if self.demo { Ok(()) } else { tray::set_autostart(on) } {
            Ok(()) => self.autostart = on,
            Err(e) => self.out.send(Msg::Error(format!("Windows did not take that: {e}"))),
        }
    }

    /// Stops the music after the time of this choice.
    pub fn set_sleep(&mut self, choice: usize) {
        self.sleep_choice = choice;
        let time = Duration::from_secs(SLEEP[choice].0 * 60);
        self.sleep = (choice > 0).then(|| Instant::now() + time);
        if choice > 0 {
            let out = self.out.clone();
            std::thread::spawn(move || {
                std::thread::sleep(time);
                out.send(Msg::Sleep);
            });
        }
    }

    pub fn show_tip(&mut self) {
        let now = self.current();
        let tip = match &now.track {
            Some(t) if now.playing() => format!("{}\n{}", t.name, crate::model::names(&t.artists)),
            Some(t) => format!("{}\nPaused", t.name),
            None => "Tonearm".into(),
        };
        if tip != self.tip {
            tray::tip(&tip);
            self.tip = tip;
        }
    }

    // ----- account -----

    pub fn login(&mut self) {
        self.setup.waiting = true;
        self.job(Job::Login { client_id: self.setup.client_id.trim().into() });
    }

    fn logged_out(&mut self) {
        self.logged_in = false;
        self.me = None;
        self.lists.clear();
        self.mixed = None;
        self.hearts.clear();
        self.asked.clear();
        self.back.clear();
        self.forward.clear();
        self.route = Route::Setup;
    }

    // ----- messages, keys, settings -----

    pub fn receive(&mut self, ctx: &mut Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Open(url) => ctx.host_commands.push(HostCommand::OpenUrl(url)),
                Msg::Login(result) => {
                    self.setup.waiting = false;
                    match result {
                        Ok(()) => {
                            self.logged_in = true;
                            ctx.show_window();
                            ctx.toast(Some(Icon::Check), "Logged in");
                            if self.ready() {
                                self.route = Route::Home;
                            }
                            self.begin();
                        }
                        // The user just pressed the button again.
                        Err(e) if e.contains("newer login") => self.setup.waiting = true,
                        Err(e) => ctx.toast(Some(Icon::Warning), e),
                    }
                }
                Msg::LoggedOut => self.logged_out(),
                Msg::Me(Ok(me)) => self.me = Some(me),
                Msg::Me(Err(Fail::Login)) => self.logged_out(),
                Msg::Me(Err(e)) => ctx.toast(Some(Icon::Warning), e.to_string()),
                Msg::List { key, first, result } => self.arrived(key, first, result),
                Msg::Saved(asked, flags) => {
                    self.asking &= asked.is_empty();
                    self.hearts.extend(flags);
                }
                Msg::Changed(key) => {
                    let sidebar = ["playlists", "artists", "albums"].contains(&key.as_str());
                    if sidebar || self.lists_of(&self.route).contains(&key) && key != "liked" {
                        self.reload(&key);
                    } else {
                        // Read again when it is opened.
                        self.lists.remove(&key);
                        if self.route == Route::Liked {
                            self.want("liked");
                        }
                    }
                }
                Msg::Toast(t) => ctx.toast(Some(Icon::Check), t),
                Msg::Error(e) => ctx.toast(Some(Icon::Warning), e),
                Msg::Phase(p) => {
                    self.phase = p;
                    self.now.paired &= self.phase == Phase::Running;
                    if self.phase == Phase::Expired && self.settings.system.auto_update {
                        self.send(Cmd::Install);
                    }
                }
                Msg::Now(n) => {
                    let first = n.paired && !self.now.paired;
                    let heard = |n: &Now| n.playing() && n.active;
                    if heard(&n) && !heard(&self.now) {
                        self.last = None;
                        self.hush(None);
                    }
                    let before = std::mem::replace(&mut self.now, *n);
                    self.mixed_heard(&before);
                    self.quiet = if self.now.playing() { None } else { self.quiet.or(Some(Instant::now())) };
                    self.show_tip();
                    if self.now.paired && std::mem::take(&mut self.resume) {
                        self.send(Cmd::Play(None));
                    }
                    if first && self.logged_in && self.route == Route::Setup {
                        self.route = Route::Home;
                        self.open_lists();
                    }
                }
                Msg::Image { menu: false, key, pixels } => self.covers.loaded(ctx, key, pixels),
                Msg::Image { key, pixels, .. } => self.menu.arrived.push((key, pixels)),
                Msg::Lyrics(uri, l) if uri == self.lyrics.0 => self.lyrics.1 = l,
                // Of a song that is over.
                Msg::Lyrics(..) => {}
                Msg::Tray(click) => self.tray_click(ctx, click),
                Msg::Update(n) => self.news(ctx, n),
                Msg::Sleep => {
                    // An earlier timer that was changed since.
                    if self.sleep.is_some_and(|at| at <= Instant::now()) {
                        (self.sleep, self.sleep_choice) = (None, 0);
                        self.send(Cmd::Pause);
                        self.hush(None);
                    }
                }
                Msg::MediaKey(c) => self.bar(c),
                Msg::Turn => self.turn(),
                Msg::Site(site, w) => self.site_said(ctx, site, w),
                Msg::Head(c) => self.head_known(c),
                Msg::Go(uri) => self.open_uri(&uri),
                Msg::Google(result) => {
                    // The user just pressed the button again.
                    self.tube.waiting = result.as_ref().is_err_and(|e| e.contains("newer login"));
                    match result {
                        Ok(()) => {
                            self.forget_tube(true);
                            ctx.show_window();
                            ctx.toast(Some(Icon::Check), "Logged in to Google");
                        }
                        Err(_) if self.tube.waiting => {}
                        Err(e) => ctx.toast(Some(Icon::Warning), e),
                    }
                }
                Msg::Video(to) => self.video_to(to),
                Msg::VideoSized => self.deck(Site::YouTube).view.fit(),
                Msg::SettingsFile(time) => {
                    // Not our own write: the user edited the file.
                    if time != self.file_time {
                        let file = self.dir.join("settings.toml");
                        match std::fs::read_to_string(&file).map_err(|e| e.to_string()).and_then(|t| Settings::parse(&t)) {
                            Ok(s) if s != self.settings => {
                                self.settings = s.clone();
                                self.written = s;
                                ctx.toast(Some(Icon::Check), "Settings file read again");
                            }
                            Ok(_) => {}
                            Err(e) => ctx.toast(Some(Icon::Warning), format!("settings.toml: {e}")),
                        }
                    }
                }
            }
        }
        self.show_video(ctx);
    }

    /// A video that was started from the tray or with a media key needs the window.
    fn show_video(&self, ctx: &mut Context) {
        let d = &self.decks[Site::YouTube as usize];
        if d.now.playing() && !d.view.popped() && self.hidden() {
            ctx.show_window();
        }
    }

    fn keys(&mut self, ctx: &mut Context) {
        let held = ctx.input.modifiers;
        if ctx.input.take_back() || held.alt && ctx.input.take_key(Key::Left) {
            self.go(true);
        }
        if ctx.input.take_forward() || held.alt && ctx.input.take_key(Key::Right) {
            self.go(false);
        }
        if held.command {
            for key in ['f', 'k', 'l'] {
                if ctx.input.take_key(Key::Char(key)) {
                    self.focus_search = true;
                }
            }
            if ctx.input.take_key(Key::Char(',')) {
                self.open(Route::Settings);
            }
        }
        let filled = matches!(self.deck(Site::YouTube).view.place, Place::Window | Place::Screen);
        if filled && !ctx.any_popup_open() && ctx.input.take_key(Key::Escape) {
            self.out.send(Msg::Video(Place::Page));
        }
        if self.typing {
            return;
        }
        if held.command {
            if ctx.input.take_key(Key::Right) {
                self.bar(Cmd::Next);
            }
            if ctx.input.take_key(Key::Left) {
                self.bar(Cmd::Previous);
            }
            if ctx.input.take_key(Key::Up) {
                self.set_volume((self.shown_volume() + 5.0).min(100.0), true);
            }
            if ctx.input.take_key(Key::Down) {
                self.set_volume((self.shown_volume() - 5.0).max(0.0), true);
            }
        } else if ctx.input.take_key(Key::Space) {
            self.bar(Cmd::Play(None));
        }
    }

    fn keep_settings(&mut self, ctx: &mut Context) {
        if self.settings == self.written {
            self.edited = None;
            return;
        }
        let since = *self.edited.get_or_insert_with(Instant::now);
        let wait = Duration::from_millis(500);
        if since.elapsed() < wait || ctx.input.down {
            ctx.request_repaint_after(wait);
            return;
        }
        self.write_settings();
    }

    fn write_settings(&mut self) {
        let file = self.dir.join("settings.toml");
        if let Err(e) = self.settings.save(&file) {
            self.out.send(Msg::Error(format!("The settings could not be saved: {e}")));
        }
        self.file_time = std::fs::metadata(&file).and_then(|m| m.modified()).ok();
        self.written = self.settings.clone();
        self.edited = None;
    }

    pub fn apply_look(&mut self, ctx: &mut Context) {
        if self.look.as_ref() == Some(&self.settings.look) {
            return;
        }
        let l = &self.settings.look;
        let t = &mut ctx.theme;
        t.dark = l.dark;
        t.accent = Color::hex(l.accent.0);
        t.glass_tint = l.panels;
        t.adaptive = false;
        t.reduce_motion = l.calm;
        // Nothing shines through a fully solid panel, so the glass can be left out.
        t.flat = (l.panels >= 0.99).then(|| Color::hex(l.background.0).lerp(if l.dark { Color::WHITE } else { Color::BLACK }, 0.07));
        t.control_height = 34.0;
        ctx.text.sans = if l.font.is_empty() { self.standard_font() } else { l.font.clone() };
        self.look = Some(l.clone());
    }

    fn standard_font(&self) -> String {
        STANDARD.get().cloned().unwrap_or_default()
    }

    /// Everything before drawing.
    pub fn prepare(&mut self, ctx: &mut Context) {
        self.receive(ctx);
        self.apply_look(ctx);
        self.keys(ctx);
        self.search_when_ready(ctx);
        self.typing = false;
    }

    /// Everything after drawing.
    pub fn finish(&mut self, ctx: &mut Context) {
        self.ask_hearts();
        self.keep_settings(ctx);
        update::AUTO.store(self.settings.system.auto_update, Relaxed);
        self.show_video(ctx);
        if self.current().playing() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }

    pub fn start_up(&mut self, ctx: &mut Context) {
        if let Some(w) = ctx.waker() {
            let _ = self.out.waker.set(w);
        }
        let _ = STANDARD.set(ctx.text.sans.clone());
        self.add_fonts(ctx);
        tray::start(&self.dir, self.out.clone());
    }

    pub fn add_fonts(&self, ctx: &mut Context) {
        // Fonts the user has put beside the settings.
        if let Ok(files) = std::fs::read_dir(self.dir.join("fonts")) {
            for f in files.flatten() {
                if let Ok(bytes) = std::fs::read(f.path()) {
                    ctx.text.add_font(bytes);
                }
            }
        }
    }

    pub fn outbox(&self) -> Outbox {
        self.out.clone()
    }

    pub fn out(&self) -> &Outbox {
        &self.out
    }

    /// Saves at once, for the end of the app.
    pub fn close(&mut self) {
        tray::remove();
        if self.ready() {
            self.settings.playback.volume = self.now.volume;
        }
        if self.settings != self.written {
            self.write_settings();
        }
    }
}

static STANDARD: OnceLock<String> = OnceLock::new();

fn config(s: &Settings) -> Config {
    let p = &s.playback;
    Config { device: p.device.clone(), volume: p.volume, loudness: p.loudness.clone(), exclusive: p.exclusive }
}
