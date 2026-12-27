//! The login, the lists and the player, run against the made-up Spotify of the demo.

use crate::api::{Fail, Job, Web};
use crate::player::{Cmd, Config, Repeat};
use crate::{Msg, Outbox, api, demo, player};
use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

pub fn outbox() -> (Outbox, Receiver<Msg>) {
    let (tx, rx) = channel();
    (Outbox { tx, waker: Arc::new(OnceLock::new()) }, rx)
}

fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("tonearm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// Waits for the first message `f` wants.
fn wait<T>(rx: &Receiver<Msg>, mut f: impl FnMut(Msg) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(10);
    while let Ok(m) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        if let Some(t) = f(m) {
            return t;
        }
    }
    panic!("no such message within ten seconds");
}

fn visit(path: &str) -> String {
    let mut s = std::net::TcpStream::connect("127.0.0.1:8898").unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
    let mut answer = String::new();
    let _ = s.read_to_string(&mut answer);
    answer
}

#[test]
fn login_library_search_and_playing() {
    let demo = demo::start();
    let dir = folder("web");
    let web = Arc::new(Web::new(dir.clone(), &demo.base, &demo.base));
    let (out, rx) = outbox();
    let config = Config { device: "Tonearm".into(), volume: 30, loudness: "off".into(), exclusive: false };
    let player = player::start(dir.clone(), config, Some(demo.player_port), out.clone());
    assert_eq!(web.fetch("liked", None).unwrap_err(), Fail::Login);

    // The browser part of the login, with a wrong and a cancelled attempt first.
    let jobs = api::start(web.clone(), out, player.clone());
    let begin = || {
        jobs.send(Job::Login { client_id: "my-app".into() }).unwrap();
        let url = wait(&rx, |m| if let Msg::Open(u) = m { Some(u) } else { None });
        assert!(url.contains("code_challenge_method=S256") && url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8898%2Fcallback"), "{url}");
        url.split("state=").nth(1).unwrap().split('&').next().unwrap().to_owned()
    };
    let result = || wait(&rx, |m| if let Msg::Login(r) = m { Some(r) } else { None });
    let state = begin();
    assert!(visit("/callback?code=evil&state=wrong").starts_with("HTTP/1.1 404"));
    assert!(visit(&format!("/callback?error=access_denied&state={state}")).contains("did not work"));
    assert!(result().unwrap_err().contains("cancelled"));
    let state = begin();
    assert!(visit(&format!("/callback?code=good&state={state}")).contains("You are logged in"));
    assert_eq!(result(), Ok(()));
    assert!(web.logged_in() && web.client_id() == "my-app");
    let sent = demo.log().into_iter().find(|l| l.contains("code=good")).unwrap();
    assert!(sent.contains("code_verifier=") && !sent.contains("secret"));
    // A new start only needs the saved login.
    let web = Arc::new(Web::new(dir.clone(), &demo.base, &demo.base));

    // Lists, part by part.
    let first = web.fetch("liked", None).unwrap();
    assert_eq!((first.tracks.len(), first.total, first.next.as_deref()), (50, 260, Some("50")));
    let last = web.fetch("liked", Some("250")).unwrap();
    assert_eq!((last.tracks.len(), last.next), (10, None));
    let albums = web.fetch("albums", None).unwrap().cards;
    let album = web.fetch(&format!("album:{}", crate::model::split(&albums[1].uri).1), None).unwrap();
    assert_eq!((album.head.as_ref().unwrap(), album.tracks.len()), (&albums[1], 9));
    assert_eq!(album.tracks[0].cover, albums[1].cover);
    assert_eq!(web.fetch("artists", None).unwrap().cards.len(), 6);
    assert_eq!(web.fetch("songs-by:Paper Harbor", None).unwrap().tracks.len(), 10);
    assert_eq!(web.fetch("search:artist:harbor", None).unwrap().cards[0].name, "Paper Harbor");
    assert!(web.fetch("recents", None).unwrap().tracks.len() > 40);
    // Someone else's playlist shows its name, but Spotify keeps its songs back.
    let other = web.fetch("playlist:demoplaylist000000001", None).unwrap();
    assert!(other.head.is_some() && other.tracks.is_empty());

    // Playing a song in the middle of a playlist, then the buttons.
    let list = web.fetch("playlist:demoplaylist000000002", None).unwrap();
    let start = list.tracks[5].uri.clone();
    let jobs = api::start(web.clone(), Outbox { ..outbox().0 }, player.clone());
    let context = "spotify:playlist:demoplaylist000000002";
    jobs.send(Job::Play { context: context.into(), uris: vec![], start: start.clone(), device: "Tonearm".into() }).unwrap();
    let state = |f: &dyn Fn(&player::Now) -> bool| wait(&rx, |m| if let Msg::Now(n) = m { f(&n).then_some(*n) } else { None });
    let now = state(&|n| n.track.as_ref().is_some_and(|t| t.uri == start));
    assert!(now.playing() && now.context.uri == context && now.quality == "Lossless 24-bit");
    player.send(Cmd::Next).unwrap();
    state(&|n| n.track.as_ref().is_some_and(|t| t.uri == list.tracks[6].uri));
    player.send(Cmd::Repeat(Repeat::Song)).unwrap();
    state(&|n| n.repeat == Repeat::Song);
    player.send(Cmd::Pause).unwrap();
    state(&|n| !n.playing());
    player.send(Cmd::Seek(50_000)).unwrap();
    state(&|n| n.position_ms() == 50_000);
    player.send(Cmd::Volume(12)).unwrap();
    state(&|n| n.volume == 12);

    // Hearts and playlists.
    let (out, rx) = outbox();
    let jobs = api::start(web.clone(), out, player);
    let song = album.tracks[0].uri.clone();
    jobs.send(Job::Save { uri: song.clone(), on: true }).unwrap();
    wait(&rx, |m| matches!(m, Msg::Changed(k) if k == "liked").then_some(()));
    assert_eq!(web.fetch("liked", None).unwrap().tracks[0].uri, song);
    jobs.send(Job::Saved(vec![song.clone(), "spotify:track:none".into()])).unwrap();
    let flags = wait(&rx, |m| if let Msg::Saved(_, f) = m { Some(f) } else { None });
    assert_eq!(flags, [(song.clone(), true), ("spotify:track:none".into(), false)]);
    jobs.send(Job::Create { name: "Mine".into() }).unwrap();
    wait(&rx, |m| matches!(m, Msg::Changed(k) if k == "playlists").then_some(()));
    let mine = web.fetch("playlists", None).unwrap().cards.remove(0);
    assert_eq!(mine.name, "Mine");
    jobs.send(Job::AddTo { playlist: mine.clone(), tracks: vec![song.clone()] }).unwrap();
    wait(&rx, |m| matches!(m, Msg::Toast(_)).then_some(()));
    let key = format!("playlist:{}", crate::model::split(&mine.uri).1);
    assert_eq!(web.fetch(&key, None).unwrap().tracks[0].uri, song);

    // A login Spotify no longer accepts is removed, everything else would ask forever.
    crate::secret::save(&dir, &crate::secret::Login { client_id: "my-app".into(), refresh_token: "revoked".into() }).unwrap();
    let web = Web::new(dir.clone(), &demo.base, &demo.base);
    assert_eq!(web.fetch("liked", None).unwrap_err(), Fail::Login);
    assert!(!web.logged_in() && web.client_id() == "my-app");
    std::fs::remove_dir_all(dir).unwrap();

    crate::tube::login_test(&demo, &visit);
}

/// The app in a window nobody sees.
struct Stage {
    app: crate::app::Tonearm,
    screen: rust_glass::headless::Headless,
    dir: std::path::PathBuf,
    size: (u32, u32),
    /// The screen shows the small window above the tray icon.
    menu: bool,
}

/// Draws that window like the main one.
struct Above<'a>(&'a mut crate::app::Tonearm);

impl rust_glass::App for Above<'_> {
    fn zoom(&self) -> f32 {
        self.0.zoom()
    }
    fn update(&mut self, ctx: &mut rust_glass::Context, info: &rust_glass::FrameInfo) {
        self.0.flyout(ctx, info);
    }
}

impl Stage {
    fn new(name: &str, login: bool) -> Stage {
        Stage::sized(name, login, (1180, 760))
    }

    fn sized(name: &str, login: bool, size: (u32, u32)) -> Stage {
        let dir = folder(name);
        if login {
            crate::secret::save(&dir, &crate::secret::Login { client_id: "demo".into(), refresh_token: "demo".into() }).unwrap();
        }
        let app = crate::app::Tonearm::new(dir.clone(), Some(demo::start()));
        let mut screen = rust_glass::headless::Headless::new(size.0, size.1, 1.0).unwrap();
        screen.ctx.set_accessibility(true);
        let mut s = Stage { app, screen, dir, size, menu: false };
        s.wait();
        s
    }

    fn send(&mut self, events: &[rust_glass::input::Event]) {
        if self.menu {
            self.app.receive(&mut self.screen.ctx);
            self.screen.step(&mut Above(&mut self.app), 0.05, events);
        } else {
            self.screen.step(&mut self.app, 0.05, events);
        }
    }

    /// From here on, this is about the window above the tray icon.
    fn open_menu(&mut self) {
        let (w, h) = self.app.menu_size();
        self.size = (w as u32, h as u32);
        self.screen = rust_glass::headless::Headless::new(self.size.0, self.size.1, 1.0).unwrap();
        self.screen.ctx.set_accessibility(true);
        self.menu = true;
        self.wait();
    }

    /// The lists and covers come from other threads.
    fn wait(&mut self) {
        for i in 0..24 {
            self.send(&[]);
            if i < 14 {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }

    fn shoot(&mut self, name: &str) {
        self.wait();
        std::fs::create_dir_all("target/pictures").unwrap();
        let img = image::RgbaImage::from_raw(self.size.0, self.size.1, self.screen.pixels()).unwrap();
        image::DynamicImage::ImageRgba8(img).to_rgb8().save(format!("target/pictures/{name}.png")).unwrap();
    }

    fn find(&self, label: &str) -> rust_glass::Vec2 {
        let nodes = self.screen.ctx.access_nodes();
        let node = nodes.iter().find(|n| n.label == label);
        node.unwrap_or_else(|| panic!("no \"{label}\" among {:?}", nodes.iter().map(|n| &n.label).collect::<Vec<_>>())).rect.center()
    }

    fn click_at(&mut self, at: rust_glass::Vec2) {
        use rust_glass::input::Event::*;
        self.send(&[PointerMoved(at)]);
        self.send(&[PointerDown]);
        // A finger needs a while.
        for _ in 0..4 {
            self.send(&[]);
        }
        self.send(&[PointerUp]);
        self.wait();
    }

    /// The button `label` that only shows while the pointer is in `r`.
    fn find_in(&mut self, r: rust_glass::Rect, label: &str) -> rust_glass::Vec2 {
        self.send(&[rust_glass::input::Event::PointerMoved(r.center())]);
        self.wait();
        let nodes = self.screen.ctx.access_nodes();
        nodes.iter().find(|n| n.label == label && r.contains(n.rect.center())).unwrap_or_else(|| panic!("no \"{label}\" in {r:?}: {:?}", nodes.iter().map(|n| (&n.label, n.rect.center())).collect::<Vec<_>>())).rect.center()
    }

    fn click(&mut self, label: &str) {
        self.click_at(self.find(label));
    }

    fn drag(&mut self, from: rust_glass::Vec2, to: rust_glass::Vec2) {
        use rust_glass::input::Event::*;
        self.send(&[PointerMoved(from)]);
        self.send(&[PointerDown]);
        for i in 1..=10 {
            self.send(&[PointerMoved(from.lerp(to, i as f32 / 10.0))]);
        }
        self.send(&[]);
        self.send(&[PointerUp]);
        self.wait();
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Uses the app with mouse and keyboard: `cargo test clicks -- --ignored`.
#[test]
#[ignore = "needs a graphics card"]
fn clicks() {
    use crate::app::Route;
    use rust_glass::input::{Event, Key, Modifiers};
    use rust_glass::vec2;
    let mut s = Stage::new("clicks", true);
    let key = |k| Event::Key(k);

    // Buttons, keys, volume and time line.
    assert!(s.app.now.playing());
    s.click("Pause");
    assert!(!s.app.now.playing());
    s.send(&[key(Key::Space)]);
    s.wait();
    assert!(s.app.now.playing());
    let first = s.app.now.track.clone().unwrap();
    s.click("Next");
    assert_ne!(s.app.now.track.clone().unwrap(), first);
    s.click("Repeat");
    assert_eq!(s.app.now.repeat, Repeat::List);
    s.click("Shuffle");
    assert!(s.app.now.shuffle);
    let volume = s.find("Volume");
    s.drag(volume, volume + vec2(200.0, 0.0));
    assert_eq!(s.app.now.volume, 100);
    s.click("Mute");
    assert_eq!(s.app.now.volume, 0);
    s.click("Unmute");
    assert_eq!(s.app.now.volume, 100);
    // The DJ, and past its first block of songs.
    s.click("Start DJ");
    assert_eq!((s.app.now.context.uri.as_str(), s.app.now.until_talk()), (crate::model::DJ, 4));
    s.click("Next");
    let after = s.app.now.upcoming[3].uri.clone();
    assert_eq!(s.app.now.upcoming[2].name, "DJ");
    s.click("Pause");
    s.app.open(Route::Queue);
    s.shoot("dj");
    s.click("Switch it up");
    assert_eq!(s.app.now.track.as_ref().unwrap().uri, after);
    assert!(s.app.now.playing());

    s.click("Position in the song");
    let (at, length) = (s.app.now.position_ms(), s.app.now.track.as_ref().unwrap().ms);
    assert!((length * 4 / 10..length * 6 / 10).contains(&at), "{at} of {length}");

    // A song in the middle of Liked Songs, by double click.
    s.click("Liked Songs");
    assert_eq!(s.app.route, Route::Liked);
    let song = s.app.lists["liked"].tracks[2].clone();
    let row = vec2(560.0, 479.0);
    use Event::*;
    s.send(&[PointerMoved(row)]);
    for e in [PointerDown, PointerUp, PointerDown, PointerUp] {
        s.send(&[e]);
    }
    s.wait();
    assert_eq!(s.app.now.track.as_ref().unwrap().uri, song.uri);
    assert_eq!(s.app.now.upcoming[0].uri, s.app.lists["liked"].tracks[3].uri);

    // Its menu: into a playlist, then to the album and back.
    s.send(&[PointerMoved(row)]);
    s.send(&[SecondaryDown]);
    s.shoot("menu");
    s.click("Add to playlist…");
    s.shoot("menu-playlists");
    let before = 30;
    // The menu is drawn last; the sidebar has an entry of the same name.
    let entry = s.screen.ctx.access_nodes().iter().rfind(|n| n.label == "Late Night Drive").unwrap().rect.center();
    s.click_at(entry);
    s.app.open(Route::Item("spotify:playlist:demoplaylist000000000".into()));
    s.wait();
    assert_eq!(s.app.lists["playlist:demoplaylist000000000"].total, before + 1);
    s.click("Back");
    assert_eq!(s.app.route, Route::Liked);

    // Scrolling reads the rest of the list.
    assert_eq!(s.app.lists["liked"].tracks.len(), 50);
    for _ in 0..12 {
        s.send(&[PointerMoved(row), Scroll(vec2(0.0, -600.0))]);
    }
    s.wait();
    s.wait();
    assert!(s.app.lists["liked"].tracks.len() > 50);
    s.shoot("scrolled");

    // Typing a search. The space belongs to the words, not to the player.
    let playing = s.app.now.playing();
    s.send(&[Event::Modifiers(Modifiers { ctrl: true, command: true, ..Default::default() })]);
    s.send(&[key(Key::Char('f'))]);
    s.send(&[Event::Modifiers(Modifiers::default())]);
    s.wait();
    s.send(&[Text("paper".into())]);
    s.send(&[key(Key::Space), Text(" ".into())]);
    s.send(&[Text("harbor".into())]);
    s.send(&[key(Key::Enter)]);
    s.wait();
    assert_eq!((s.app.words.as_str(), &s.app.route), ("paper harbor", &Route::Search));
    assert_eq!(s.app.now.playing(), playing);
    s.click("Artists");
    s.wait();
    s.click("Paper Harbor");
    assert!(matches!(&s.app.route, Route::Item(u) if u.contains("artist")));

}

/// The buttons that only show under the pointer: they must stay until the click is complete.
#[test]
#[ignore = "needs a graphics card"]
fn clicks_on_hover_buttons() {
    use crate::app::Route;
    use rust_glass::{Rect, vec2};
    let mut s = Stage::new("hover", true);
    s.app.open(Route::Liked);
    s.wait();
    let nodes = s.screen.ctx.access_nodes();
    let more: Vec<_> = nodes.iter().filter(|n| n.label == "More").map(|n| n.rect.center()).collect();
    let row = |i: usize| Rect { min: more[i] - vec2(950.0, 20.0), max: more[i] + vec2(20.0, 20.0) };
    for i in [3, 1, 4] {
        let at = s.find_in(row(i), "Play");
        s.click_at(at);
        assert_eq!(s.app.now.track.as_ref().unwrap().uri, s.app.lists["liked"].tracks[i].uri, "row {i}");
    }
    let at = s.find_in(row(4), "Play");
    s.click_at(at);
    assert!(!s.app.now.playing(), "the same button pauses the song");

    s.app.open(Route::Home);
    s.wait();
    let nodes = s.screen.ctx.access_nodes();
    let card = nodes.iter().find(|n| n.rect.height() > 120.0 && n.rect.width() < 300.0).expect("a card").rect;
    let at = s.find_in(card, "Play");
    s.click_at(at);
    assert!(s.app.now.playing() && s.app.route == Route::Home, "the button, not the card");
}

/// Uses the small window above the tray icon.
#[test]
#[ignore = "needs a graphics card"]
fn clicks_in_the_menu() {
    use crate::app::Route;
    use crate::update::News;
    use rust_glass::context::HostCommand;
    let mut s = Stage::new("menu", true);
    s.open_menu();
    s.shoot("tray");
    s.click("Pause");
    assert!(!s.app.now.playing());
    s.click("Play");
    let first = s.app.now.track.clone().unwrap();
    s.click("Next");
    assert_ne!(s.app.now.track.clone().unwrap(), first);
    let volume = s.find("Volume");
    s.drag(volume, volume + rust_glass::vec2(300.0, 0.0));
    assert_eq!(s.app.now.volume, 100);
    s.click("Start DJ");
    assert_eq!(s.app.now.context.uri, crate::model::DJ);
    s.click("Play Liked Songs");
    s.wait();
    assert_eq!(s.app.now.track.as_ref().unwrap().uri, s.app.lists["liked"].tracks[0].uri);

    // The sleep timer: set, changed, run out.
    s.click("30");
    assert!(s.app.sleep.is_some());
    s.app.outbox().send(crate::Msg::Sleep);
    s.wait();
    assert!(s.app.now.playing(), "an earlier timer no longer counts");
    s.find("Stops in 30 min");
    s.shoot("tray-sleep");
    s.app.sleep = Some(std::time::Instant::now());
    s.app.outbox().send(crate::Msg::Sleep);
    s.wait();
    assert!(!s.app.now.playing() && s.app.sleep.is_none() && s.app.sleep_choice == 0);

    // The switches, by row; each one flips once. The demo leaves Windows alone.
    s.click("Keep playing when closed");
    assert!(!s.app.settings.system.stay);
    s.click("Start with Windows");
    assert!(s.app.autostart);
    s.click("Update by itself");
    assert!(!s.app.settings.system.auto_update);
    let switch = s.find("Update by itself");
    s.click_at(rust_glass::vec2(s.size.0 as f32 - 48.0, switch.y));
    assert!(s.app.settings.system.auto_update);

    // News only wait here, because the music has just stopped.
    s.app.outbox().send(crate::Msg::Update(News::App));
    s.wait();
    assert_eq!(s.app.update, News::App);
    s.shoot("tray-update");
    s.app.outbox().send(crate::Msg::Update(News::Player));
    s.wait();
    s.click("Install");
    assert_eq!(s.app.update, News::Current);

    let asked = |s: &mut Stage, name: &str| {
        s.screen.ctx.host_commands.clear();
        s.click(name);
        std::mem::take(&mut s.screen.ctx.host_commands)
    };
    assert!(matches!(asked(&mut s, "Open Tonearm")[..], [HostCommand::Flyout(None), HostCommand::Show]));
    assert!(matches!(asked(&mut s, "Settings")[..], [HostCommand::Flyout(None), HostCommand::Show]));
    assert_eq!(s.app.route, Route::Settings);
    assert!(!s.app.quitting);
    assert!(matches!(asked(&mut s, "Quit")[..], [HostCommand::Flyout(None), HostCommand::Close]));
    assert!(s.app.may_close(&mut s.screen.ctx));
}

/// Changes the settings with the mouse and in the file.
#[test]
#[ignore = "needs a graphics card"]
fn clicks_in_settings() {
    use rust_glass::input::Event::*;
    use rust_glass::vec2;
    let mut s = Stage::new("settings", true);
    // A theme, a color of one's own, and the file it ends up in.
    s.click("Settings");
    s.click("Theme Rose");
    assert_eq!(s.app.settings.look.name, "Rose");
    std::thread::sleep(Duration::from_millis(600));
    s.wait();
    let file = s.dir.join("settings.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("accent = \"#FF7FA8\""), "{text}");
    // Editing the file by hand changes the open app.
    std::thread::sleep(Duration::from_millis(1200));
    s.wait();
    std::fs::write(&file, text.replace("#FF7FA8", "#00FF00")).unwrap();
    std::thread::sleep(Duration::from_millis(1300));
    s.wait();
    assert_eq!(s.app.settings.look.accent.0, 0x00FF00);

    // Moving and hiding sidebar entries.
    s.app.settings.look = crate::settings::built_in().remove(0);
    for _ in 0..3 {
        s.send(&[PointerMoved(vec2(600.0, 400.0)), Scroll(vec2(0.0, -470.0))]);
    }
    s.wait();
    s.shoot("settings-layout");
    // The switch on the page, not the button in the player bar.
    let shuffle = s.screen.ctx.access_nodes().iter().map(|n| (&n.label, n.rect.center())).find(|(l, at)| *l == "Shuffle" && at.x > 900.0).unwrap().1;
    s.click_at(shuffle);
    assert!(!s.app.settings.layout.player_center[0].show);
    assert_eq!(s.screen.ctx.access_nodes().iter().filter(|n| n.label == "Shuffle").count(), 1);
    let grip = vec2(500.0, shuffle.y);
    s.drag(grip, grip + vec2(0.0, 76.0));
    let order: Vec<_> = s.app.settings.layout.player_center.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(order, ["previous", "play", "shuffle", "next", "repeat"]);
}

#[test]
#[ignore = "needs a graphics card; writes pictures to target/pictures"]
fn pictures() {
    use crate::app::Route;
    use crate::settings;
    let mut s = Stage::new("pictures", true);
    s.shoot("home");
    for (name, route) in [
        ("liked", Route::Liked),
        ("library", Route::Library),
        ("artist", Route::Item("spotify:artist:demoartist000000003".into())),
        ("album", Route::Item("spotify:album:demoalbum000000003".into())),
        ("queue", Route::Queue),
        ("playing", Route::Playing),
        ("settings", Route::Settings),
    ] {
        s.app.open(route);
        s.shoot(name);
    }
    s.app.settings.look = settings::built_in().remove(6);
    s.app.settings.layout.sidebar_right = true;
    s.app.settings.layout.player_top = true;
    s.app.settings.layout.sidebar_width = 64.0;
    s.app.open(Route::Home);
    s.shoot("daylight");
    s.app.settings.look = settings::Look { panels: 1.0, corners: 0.0, density: settings::Density::Compact, size: 0.9, ..settings::built_in().remove(5) };
    s.app.settings.layout = settings::Layout::default();
    s.app.open(Route::Liked);
    s.shoot("black");
}

/// The smallest window, and the lower half of the settings.
#[test]
#[ignore = "needs a graphics card; writes pictures to target/pictures"]
fn small_window() {
    use crate::app::Route;
    let mut s = Stage::sized("small", true, (760, 520));
    s.shoot("small-home");
    s.app.open(Route::Liked);
    s.shoot("small-liked");
    s.app.open(Route::Playing);
    s.shoot("small-playing");
    s.app.open(Route::Lyrics);
    s.shoot("small-lyrics");
    s.app.open(Route::Settings);
    s.wait();
    s.send(&[rust_glass::input::Event::PointerMoved(rust_glass::vec2(500.0, 300.0)), rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, -9000.0))]);
    s.shoot("small-settings");
    s.send(&[rust_glass::input::Event::Scroll(rust_glass::vec2(0.0, 190.0))]);
    s.find("Update by itself");
    s.shoot("small-tray");
}

/// The first start: nothing is connected yet.
#[test]
#[ignore = "needs a graphics card; writes pictures to target/pictures"]
fn first_start() {
    let mut s = Stage::new("first", false);
    s.app.phase = player::Phase::Missing;
    s.app.now.paired = false;
    s.shoot("setup");
}

/// Lyrics follow the song, lead to a place in it, and are only looked up while they are on screen.
#[test]
#[ignore = "needs a graphics card"]
fn clicks_in_lyrics() {
    use crate::app::Route;
    use crate::lyrics::Lyrics;
    let mut s = Stage::new("lyrics", true);
    let files = |s: &Stage| std::fs::read_dir(s.dir.join("lyrics")).map_or(0, |d| d.count());
    assert_eq!((s.app.lyrics.0.as_str(), files(&s)), ("", 0), "nobody has asked for lyrics yet");
    s.click("Lyrics");
    assert_eq!(s.app.route, Route::Lyrics);
    let Lyrics::Timed(lines) = s.app.lyrics.1.clone() else { panic!("{:?}", s.app.lyrics) };
    assert_eq!(files(&s), 1);
    // The line that is sung is where the eye is, also after a jump.
    let height = |s: &Stage, i: usize| s.find(&lines[i].1).y;
    s.app.send(Cmd::Seek(81_000));
    s.app.now.seek(81_000);
    for _ in 0..3 {
        s.wait();
    }
    let i = lines.iter().rposition(|l| l.0 <= s.app.now.position_ms()).unwrap();
    assert!((180.0..400.0).contains(&height(&s, i)), "line {i} at {}", height(&s, i));
    s.shoot("lyrics");
    // A click on a later line goes there.
    s.click(&lines[i + 2].1);
    let at = s.app.now.position_ms();
    assert!((lines[i + 2].0..lines[i + 2].0 + 3000).contains(&at), "{at} for {:?}", lines[i + 2]);

    // Songs with other kinds of answers.
    s.app.want("liked");
    s.wait();
    let mut go = |word: &str, want: &dyn Fn(&Lyrics) -> bool| {
        let song = s.app.lists["liked"].tracks.iter().find(|t| t.name.starts_with(word)).unwrap_or_else(|| panic!("no {word}")).uri.clone();
        s.app.play_from("liked", Some(&song));
        for _ in 0..3 {
            s.wait();
        }
        assert_eq!(s.app.lyrics.0, song);
        assert!(want(&s.app.lyrics.1), "{word}: {:?}", s.app.lyrics.1);
        s.shoot(&format!("lyrics-{}", word.to_lowercase()));
    };
    go("Paper", &|l| matches!(l, Lyrics::Plain(l) if l.len() == 4));
    go("Hollow", &|l| *l == Lyrics::Missing);
    go("Silver", &|l| *l == Lyrics::Instrumental);
    s.click("Lyrics");
    assert_ne!(s.app.route, Route::Lyrics, "the button closes them again");

    // A server that is not there.
    let (out, rx) = outbox();
    let ask = crate::lyrics::start("http://127.0.0.1:9".into(), s.dir.join("none"), out);
    ask.send(crate::model::Track { uri: "spotify:track:x".into(), name: "x".into(), ..Default::default() }).unwrap();
    assert!(matches!(wait(&rx, |m| if let Msg::Lyrics(_, l) = m { Some(l) } else { None }), Lyrics::Failed(_)));
}

/// YouTube with Tonearm's own lists and buttons. What the video says is made up here.
#[test]
#[ignore = "needs a graphics card"]
fn clicks_in_youtube() {
    use crate::app::Route;
    use crate::deck::{Place, Site, Word};
    use rust_glass::input::{Event, Key};
    let mut s = Stage::new("youtube", true);
    let playing = |s: &Stage| s.app.current().track.as_ref().map(|t| t.name.clone());
    let say = |s: &mut Stage, w: Word| { s.app.outbox().send(Msg::Site(Site::YouTube, w)); s.wait(); };
    let search = |s: &mut Stage, words: &str| {
        s.click_at(rust_glass::vec2(700.0, 50.0));
        s.send(&[Event::Text(words.into())]);
        s.wait();
        assert!(s.app.route != Route::Item(format!("youtube:find:{words}")), "it waits for Enter");
        s.send(&[Event::Key(Key::Enter)]);
        s.wait();
    };
    let page = rust_glass::rect(230.0, 78.0, 940.0, 586.0);
    s.click("YouTube");
    assert_eq!(s.app.route, Route::Site(Site::YouTube));
    let list = s.app.lists["youtube:popular"].tracks.clone();
    assert_eq!((list.len(), list[1].ms), (10, 187_000));
    assert_eq!(s.app.lists["youtube:playlists"].cards.len(), 9, "the likes and eight more");
    assert!(s.app.now.playing() && s.app.player_place(page).is_none());
    s.shoot("youtube-start");
    s.click("Playlists");
    s.shoot("youtube-playlists");

    // A playlist, read in two parts. What is gone from YouTube is left out.
    s.app.open_uri("youtube:playlist:PLdemo3");
    s.wait();
    s.wait();
    let list = s.app.lists["youtube:playlist:PLdemo3"].tracks.clone();
    assert_eq!(list.len(), 10);
    s.shoot("youtube-playlist");

    // A click plays it and silences Spotify; the player bar is the video's now.
    s.click(&list[0].name);
    s.wait();
    assert!(s.app.last == Some(Site::YouTube) && s.app.decks[0].now.playing() && !s.app.now.playing());
    assert_eq!(playing(&s), Some(list[0].name.clone()));
    say(&mut s, Word::Ready);
    say(&mut s, Word::Playing { at: 61.0 });
    let corner = s.app.player_place(page).unwrap();
    assert!(corner.height() >= 200.0 && corner.max.x < page.max.x && corner.max.y < page.max.y);
    let song = s.app.now.track.clone();
    // The first one with this name is in the list, the last one in the player bar.
    let bar = rust_glass::rect(10.0, 674.0, 400.0, 76.0);
    let heart = s.find_in(bar, "Save to Liked Songs");
    s.click_at(heart);
    s.click("Next");
    assert_eq!(playing(&s), Some(list[1].name.clone()));
    let heart = s.find_in(bar, "Save to Liked Songs");
    s.click_at(heart);
    s.shoot("youtube-hearts");
    assert_eq!(s.app.liked.iter().map(|t| &t.uri).collect::<Vec<_>>(), [&list[1].uri, &list[0].uri], "the newest first");
    assert_eq!(crate::liked::load(&s.app.dir).unwrap(), s.app.liked);
    s.click("Large view");
    assert_eq!(s.app.route, Route::Playing);
    assert!(s.app.player_place(page).unwrap().height() > 300.0);
    s.shoot("youtube-playing");
    s.click("Pause");
    assert!(!s.app.decks[0].now.playing() && s.app.last.is_some());

    // The video fills the window or the screen, also while it is paused, until Esc or another page.
    let (screen, room) = (rust_glass::rect(0.0, 0.0, 1180.0, 760.0), rust_glass::rect(10.0, 30.0, 1160.0, 634.0));
    let place = |s: &Stage| (s.app.decks[0].view.place, s.app.filled(screen, room));
    assert_eq!(place(&s), (Place::Page, None));
    s.click("Fill the window, Esc to leave");
    assert_eq!(place(&s), (Place::Window, Some(room)));
    s.click("Full screen, Esc to leave");
    assert_eq!(place(&s), (Place::Screen, Some(screen)));
    s.send(&[Event::Key(Key::Escape)]);
    s.wait();
    assert_eq!(place(&s), (Place::Page, None));
    s.click("Fill the window, Esc to leave");
    s.click("Queue");
    assert_eq!((s.app.route.clone(), place(&s)), (Route::Queue, (Place::Page, None)), "nothing covers the page asked for");
    s.click("Large view");
    // In a window of its own there is nothing of it here, and a second click brings it back.
    s.click("Pop out the video");
    assert!(place(&s) == (Place::Popped, None) && s.app.player_place(page).is_none());
    s.shoot("youtube-popped");
    s.click("Pop out the video");
    assert!(place(&s).0 == Place::Page && s.app.player_place(page).is_some());
    s.send(&[Event::Key(Key::Space)]);
    assert!(s.app.decks[0].now.playing(), "the space bar is the video's too");
    s.click("Queue");
    s.shoot("youtube-queue");
    let row = s.find(&list[4].name);
    s.send(&[Event::PointerMoved(row)]);
    for e in [Event::PointerDown, Event::PointerUp, Event::PointerDown, Event::PointerUp] {
        s.send(&[e]);
    }
    s.wait();
    assert_eq!(playing(&s), Some(list[4].name.clone()));

    // An update must not cut a video off. A paused one can wait.
    s.app.quiet = Some(Instant::now() - Duration::from_secs(90));
    s.app.outbox().send(Msg::Update(crate::update::News::Player));
    s.wait();
    assert_eq!(s.app.update, crate::update::News::Player);
    s.app.to_tray(&mut s.screen.ctx);
    assert!(!s.app.decks[0].now.playing(), "a video nobody sees must not play");
    s.send(&[Event::Key(Key::Space)]);
    say(&mut s, Word::Ended);
    assert_eq!(playing(&s), Some(list[5].name.clone()));
    say(&mut s, Word::Failed { code: 150 });
    assert_eq!(playing(&s), Some(list[6].name.clone()), "past one that only YouTube may play");
    assert_eq!(s.app.now.track, song, "nothing of this went to Spotify");
    s.app.settings.look.size = 0.8;
    assert_eq!(s.app.player_place(page).unwrap().height(), 250.0, "never below 200 real pixels");
    s.app.settings.look.size = 1.0;
    s.click("Pause");
    s.click("YouTube");
    assert!(s.app.player_place(page).is_none());

    // Searching.
    search(&mut s, "nothing");
    s.find("Search");
    assert!(s.app.lists["youtube:find:nothing"].tracks.is_empty());
    s.app.query.clear();
    search(&mut s, "limit");
    assert!(s.app.lists["youtube:find:limit"].error.as_ref().unwrap().contains("used up"));
    s.app.query.clear();
    search(&mut s, "music: live");
    let found = &s.app.lists["youtube:find:music: live"];
    assert_eq!(found.tracks[0].uri, "youtube:video:demo-000009", "in YouTube's order");
    assert_eq!(found.cards.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Rain & Tea", "The Quiet Engines"]);
    s.shoot("youtube-find");
    s.click("The Quiet Engines");
    assert_eq!(s.app.route, Route::Item("youtube:channel:UCdemo2".into()));
    s.wait();
    assert_eq!((s.app.lists["youtube:channel:UCdemo2"].tracks.len(), s.app.lists["youtube:channel:UCdemo2"].cards.len()), (10, 8));
    s.shoot("youtube-channel");

    // A mix begins with its video; the rest comes from the player.
    s.app.query.clear();
    search(&mut s, "https://youtu.be/demo-000003");
    let mix = "youtube:mix:demo-000003";
    assert_eq!((s.app.route.clone(), s.app.current().context.uri.as_str()), (Route::Item(mix.into()), mix));
    assert_eq!(s.app.current().upcoming.len(), 0);
    say(&mut s, Word::Mix { id: "demo-000003".into(), ids: ["demo-000005", "demo-000003", "bad'id", "demo-000007"].map(str::to_owned).to_vec() });
    let ids = |s: &Stage| s.app.lists[mix].tracks.iter().map(|t| t.uri[14..].to_owned()).collect::<Vec<_>>();
    assert_eq!(ids(&s), ["demo-000003", "demo-000005", "demo-000007"]);
    assert_eq!(s.app.current().upcoming.len(), 2);
    s.shoot("youtube-mix");

    // What has a heart is among Spotify's in Liked Songs, and they play one after the other.
    use crate::liked::ALL;
    s.app.open(Route::Liked);
    s.wait();
    s.shoot("liked-mixed");
    let all = s.app.lists[ALL].tracks.clone();
    assert_eq!((&all[0].uri, &all[1].uri, all.len()), (&list[1].uri, &list[0].uri, 52));
    s.app.play_from("liked", Some(&all[1].uri));
    s.wait();
    assert_eq!((playing(&s), s.app.current().upcoming[0].uri.clone()), (Some(all[1].name.clone()), all[2].uri.clone()));
    say(&mut s, Word::Playing { at: 1.0 });
    say(&mut s, Word::Ended);
    s.wait();
    assert!(s.app.last.is_none() && s.app.now.playing() && !s.app.decks[0].now.playing());
    assert_eq!((playing(&s), s.app.current().upcoming[0].uri.clone()), (Some(all[2].name.clone()), all[3].uri.clone()));
    s.shoot("liked-spotify-part");
    s.click("Previous");
    assert_eq!((playing(&s), s.app.now.playing()), (Some(all[1].name.clone()), false), "back over the border");
    s.click("Next");
    s.wait();
    s.click("Next");
    assert_eq!((playing(&s), s.app.last), (Some(all[3].name.clone()), None), "Spotify's own next");
    // Queued behind a song on Spotify, a video begins when that one ends.
    s.app.queue_mixed(all[0].clone());
    s.app.bar(Cmd::Seek(all[3].ms - 1500));
    for _ in 0..8 {
        s.wait();
    }
    assert_eq!((playing(&s), s.app.last), (Some(all[0].name.clone()), Some(Site::YouTube)));
    assert!(!s.app.now.playing() && s.app.current().upcoming[0].uri == all[4].uri);
    s.app.open_context();
    assert_eq!(s.app.route, Route::Liked);
    // Shuffled by Tonearm, with every song still there.
    s.app.send(Cmd::Shuffle(true));
    s.wait();
    assert_eq!(s.app.mixed.as_ref().unwrap().tracks.len(), 53);
    assert_ne!(s.app.current().upcoming[0..5], all[4..9]);
    s.app.send(Cmd::Shuffle(false));
    s.wait();
    s.app.play_uri("spotify:album:demoalbum000000003");
    s.wait();
    assert!(s.app.mixed.is_none() && s.app.last.is_none());
    for i in [1, 0] {
        s.app.like(&list[i].uri, false);
    }
    assert_eq!((s.app.liked.len(), s.app.lists[ALL].tracks.len()), (0, 50));

    // Spotify takes over again. The media keys follow whatever was heard last.
    s.app.want("liked");
    s.wait();
    s.app.play_uri("liked");
    s.wait();
    s.wait();
    assert!(s.app.now.playing() && s.app.last.is_none() && !s.app.decks[0].now.playing());
    s.app.outbox().send(Msg::MediaKey(Cmd::Play(None)));
    s.wait();
    assert!(!s.app.now.playing() && s.app.last.is_none());

    // Without the login there are the steps to get it, and without a key the ones for that.
    let end = |s: &mut Stage| {
        s.send(&[Event::PointerMoved(rust_glass::vec2(700.0, 560.0)), Event::Scroll(rust_glass::vec2(0.0, -5000.0))]);
        s.wait();
    };
    s.app.open(Route::Site(Site::YouTube));
    s.wait();
    s.click("Playlists");
    end(&mut s);
    s.click("Log out of Google");
    s.find("Google Auth Platform");
    s.shoot("youtube-login");
    end(&mut s);
    s.click("Change key");
    s.find("YouTube Data API v3");
    s.shoot("youtube-key");
}

/// The page with SoundCloud's player is not there, so the test answers for it.
#[test]
#[ignore = "needs a graphics card"]
fn clicks_in_soundcloud() {
    use crate::app::Route;
    use crate::deck::{Site, Sound, Word};
    let mut s = Stage::new("soundcloud", true);
    let say = |s: &mut Stage, w: Word| { s.app.outbox().send(Msg::Site(Site::SoundCloud, w)); s.wait(); };
    let song = |n: u64| Sound { id: n, title: format!("Demo Song {n}"), user: "Demo Artist".into(), art: String::new(), ms: 200_000.0, link: format!("https://soundcloud.com/demo-artist/song-{n}") };
    let songs = |n: u64| Some((1..=n).map(song).collect::<Vec<_>>());
    s.click("SoundCloud");
    assert_eq!(s.app.route, Route::Site(Site::SoundCloud));
    s.wait();
    say(&mut s, Word::Sounds { list: "music-charts-us/sets/all-music-genres".into(), sounds: songs(5), done: false });
    s.shoot("soundcloud-start");

    // The rest of a list that is already playing.
    s.click("Demo Song 2");
    assert!(s.app.last == Some(Site::SoundCloud) && s.app.decks[1].now.playing());
    assert_eq!(s.app.current().upcoming.len(), 3);
    say(&mut s, Word::Sounds { list: "music-charts-us/sets/all-music-genres".into(), sounds: songs(9), done: true });
    assert_eq!(s.app.current().upcoming.len(), 7);
    assert!(!s.app.now.playing(), "Spotify is silent");
    say(&mut s, Word::Playing { at: 20.0 });
    s.click("Save to Liked Songs");
    assert_eq!(s.app.liked.len(), 1);
    s.click("Large view");
    s.shoot("soundcloud-playing");
    assert!(s.app.player_place(rust_glass::rect(230.0, 78.0, 940.0, 586.0)).is_none(), "it is only heard");
    say(&mut s, Word::Ended);
    assert_eq!(s.app.current().track.as_ref().unwrap().name, "Demo Song 3");
    s.app.to_tray(&mut s.screen.ctx);
    assert!(s.app.decks[1].now.playing(), "and goes on in the tray");

    // A link, kept with the heart, and back on the first page.
    s.app.route = Route::Site(Site::SoundCloud);
    s.app.query = "https://soundcloud.com/forss/sets/soul-hack?si=1".into();
    s.app.search(true);
    s.wait();
    let set = "soundcloud:set:forss/sets/soul-hack";
    assert_eq!(s.app.route, Route::Item(set.into()));
    say(&mut s, Word::Sounds { list: "forss/sets/soul-hack".into(), sounds: songs(3), done: true });
    assert_eq!(s.app.lists[set].head.as_ref().unwrap().name, "soul hack");
    s.click("Keep on the SoundCloud page");
    assert_eq!(s.app.settings.soundcloud, ["forss/sets/soul-hack"]);
    s.shoot("soundcloud-list");
    s.click("SoundCloud");
    s.wait();
    assert_eq!(s.app.lists["soundcloud:start"].cards[0].name, "soul hack");
    s.shoot("soundcloud-kept");

    // A name nobody has.
    s.app.query = "No Body".into();
    s.app.search(true);
    s.wait();
    say(&mut s, Word::Sounds { list: "nobody".into(), sounds: songs(0), done: true });
    s.find("Search in the browser");

    // A list that made way for another is read again.
    s.app.want("soundcloud:artist:demo-artist");
    say(&mut s, Word::Sounds { list: "demo-artist".into(), sounds: None, done: false });
    assert!(!s.app.lists["soundcloud:artist:demo-artist"].loading && s.app.lists["soundcloud:artist:demo-artist"].empty_yet());
    say(&mut s, Word::Offline);
    assert!(s.app.last.is_none(), "without SoundCloud the buttons are Spotify's again");
}

/// One search for everything, and what is kept of it.
#[test]
#[ignore = "needs a graphics card"]
fn clicks_in_search() {
    use crate::app::Route;
    use crate::deck::{Site, Sound, Word};
    use rust_glass::input::{Event, Key};
    let mut s = Stage::new("search", true);
    s.app.route = Route::Home;
    let field = rust_glass::vec2(700.0, 50.0);
    s.click_at(field);
    assert_eq!(s.app.route, Route::Search, "the last searches are one click away");
    s.send(&[Event::Text("paper".into())]);
    s.wait();
    s.wait();
    assert!(s.app.lists.contains_key("find:paper") && !s.app.lists.contains_key("youtube:find:paper"), "YouTube waits longer");
    s.send(&[Event::Key(Key::Enter)]);
    s.wait();
    s.wait();
    assert_eq!(s.app.lists["youtube:find:paper"].tracks.len(), 10);
    let found = "soundcloud:find:paper";
    assert_eq!(s.app.lists[found].cards[0].uri, "soundcloud:artist:paper");
    let sound = |id, title: &str| Sound { id, title: title.into(), user: "Someone".into(), art: String::new(), ms: 100_000.0, link: "https://soundcloud.com/paper/a".into() };
    let sounds = Some(vec![sound(1, "Other"), sound(2, "Paper Planes")]);
    s.app.outbox().send(Msg::Site(Site::SoundCloud, Word::Sounds { list: "paper".into(), sounds, done: true }));
    s.wait();
    assert_eq!(s.app.lists[found].tracks.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["Paper Planes", "Other"], "the one with the word first");
    s.shoot("search-all");
    let from: Vec<_> = s.app.searches[0].songs.iter().map(|t| Site::of(&t.uri)).collect();
    assert_eq!(from, [None, None, Some(Site::YouTube), Some(Site::YouTube), Some(Site::SoundCloud), Some(Site::SoundCloud)]);
    s.click("Show all from YouTube");
    s.shoot("search-youtube");
    let row = s.find("Broken Harbor (Demo Video)");
    s.send(&[Event::PointerMoved(row)]);
    for e in [Event::PointerDown, Event::PointerUp, Event::PointerDown, Event::PointerUp] {
        s.send(&[e]);
    }
    s.wait();
    assert_eq!((s.app.last, s.app.current().playing()), (Some(Site::YouTube), true));
    // The video makes room for menus, but not for one whose row is gone.
    s.send(&[Event::PointerMoved(row), Event::SecondaryDown]);
    s.wait();
    assert!(s.screen.ctx.any_popup_open());
    s.app.search_tab = 6;
    s.shoot("search-soundcloud");
    assert!(!s.screen.ctx.any_popup_open(), "the row went with its page");
    s.app.search_tab = 0;

    // Without the words there are the last ones.
    s.app.query = "two words".into();
    s.app.search(true);
    s.wait();
    s.wait();
    s.app.query.clear();
    s.app.search(true);
    s.wait();
    assert_eq!(crate::searches::load(&s.app.dir), s.app.searches);
    s.shoot("search-recent");
    s.click("Paper Planes");
    assert_eq!((s.app.last, s.app.current().track.as_ref().unwrap().name.as_str()), (Some(Site::SoundCloud), "Paper Planes"));
    s.click("Search for paper");
    assert_eq!((s.app.words.as_str(), s.app.searches[0].words.as_str()), ("paper", "paper"));
    s.app.query.clear();
    s.app.search(true);
    s.wait();
    s.click("Forget this search");
    assert_eq!(s.app.searches.len(), 1);
}
