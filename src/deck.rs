//! Playing from other sites than Spotify, each in its own official player on a small page in the
//! window (`view.rs`). Lists, buttons and everything else around it are Tonearm's.

use crate::app::{Route, Tonearm};
use crate::model::{Link, Track, names, page_address, split};
use crate::parts::{icon_at, length, over, put};
use crate::player::{Cmd, Now};
use crate::tube::{FIND, MIX};
use crate::view::View;
use crate::{Msg, Outbox};
use rust_glass::context::{Cursor, HostCommand};
use rust_glass::prelude::*;
use rust_glass::winit::window::Fullscreen;
use serde::Deserialize;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Site {
    YouTube,
    SoundCloud,
}

impl Site {
    pub const ALL: [Site; 2] = [Site::YouTube, Site::SoundCloud];

    pub fn name(self) -> &'static str {
        match self {
            Site::YouTube => "YouTube",
            Site::SoundCloud => "SoundCloud",
        }
    }

    /// The first part of its addresses, and its name in the settings.
    pub fn id(self) -> &'static str {
        match self {
            Site::YouTube => "youtube",
            Site::SoundCloud => "soundcloud",
        }
    }

    /// Whose address, like `youtube:playlist:XYZ`, this is. `None` for Spotify's.
    pub fn of(uri: &str) -> Option<Site> {
        let first = uri.split(':').next()?;
        Site::ALL.into_iter().find(|s| s.id() == first)
    }

    pub fn page(self) -> &'static str {
        match self {
            Site::YouTube => include_str!("tube.html"),
            Site::SoundCloud => include_str!("cloud.html"),
        }
    }
}

/// Where YouTube's video is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Place {
    /// Large on the page with what is playing, in the corner of the others.
    #[default]
    Page,
    /// Over everything between the window's title and the player bar.
    Window,
    Screen,
    /// In a window of its own.
    Popped,
}

/// What a page says. Times are in seconds.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "is", rename_all = "lowercase")]
pub enum Word {
    Ready,
    Playing { at: f64 },
    /// Still playing, this far.
    At { at: f64 },
    Paused { at: f64 },
    /// How long the song is.
    Length { is_long: f64 },
    Ended,
    Failed { code: i32 },
    Offline,
    /// The player was clicked and has the keyboard now.
    Focus,
    /// The videos in YouTube's mix for the video `id`.
    Mix { id: String, ids: Vec<String> },
    /// The songs of a list on SoundCloud as far as they are known. `None` if another was asked for meanwhile.
    Sounds { list: String, sounds: Option<Vec<Sound>>, #[serde(default)] done: bool },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Sound {
    pub id: u64,
    pub title: String,
    pub user: String,
    pub art: String,
    pub ms: f64,
    pub link: String,
}

pub struct Deck {
    site: Site,
    pub now: Now,
    tracks: Vec<Track>,
    at: usize,
    /// Calls for the page, kept until it is there.
    todo: Vec<String>,
    ready: bool,
    pub view: View,
}

impl Deck {
    pub fn new(site: Site, dir: &Path, volume: u8, out: Outbox) -> Deck {
        let mut now = Now::default();
        now.volume = volume;
        Deck { site, now, tracks: Vec::new(), at: 0, todo: Vec::new(), ready: false, view: View::new(site, dir.join("web"), out) }
    }

    pub fn call(&mut self, script: String) {
        self.todo.push(script);
    }

    /// Gets another list, from which one song will be started.
    pub fn take(&mut self, tracks: Vec<Track>, context: Link, volume: u8) {
        (self.tracks, self.now.context) = (tracks, context);
        if self.now.volume != volume {
            self.now.volume = volume;
            self.call(format!("volume({volume})"));
        }
    }

    /// Passes on what the page should do. YouTube's rules forbid playing where nobody sees it.
    fn flush(&mut self, hidden: bool) {
        let seen = self.site != Site::YouTube || self.view.popped() || self.view.on_screen() && !hidden;
        while self.ready && !self.todo.is_empty() && (seen || !self.now.playing()) {
            let call = self.todo.remove(0);
            // It makes a new player, which has to get ready again.
            self.ready = !call.starts_with("mix(");
            self.view.run(&call);
        }
    }

    /// The list that is playing has grown.
    fn follow(&mut self, tracks: &[Track]) {
        let Some(now) = &self.now.track else { return };
        if let Some(i) = tracks.iter().position(|t| t.uri == now.uri) {
            (self.tracks, self.at) = (tracks.to_vec(), i);
            self.now.track = Some(tracks[i].clone());
        } else if self.tracks.len() == 1 {
            // A mix for a video that may not be in it.
            self.tracks.extend_from_slice(tracks);
        }
        self.now.upcoming = self.tracks[self.at + 1..].to_vec();
    }
}

impl Tonearm {
    pub fn deck(&mut self, site: Site) -> &mut Deck {
        &mut self.decks[site as usize]
    }

    /// What the player bar shows.
    pub fn current(&self) -> &Now {
        self.last.map_or(&self.now, |s| &self.decks[s as usize].now)
    }

    /// The site whose page is open.
    pub fn site_here(&self) -> Option<Site> {
        match &self.route {
            Route::Site(s) => Some(*s),
            Route::Item(uri) => Site::of(uri),
            _ => None,
        }
    }

    /// The buttons of the player bar and the keyboard: for whatever was heard last.
    pub fn bar(&mut self, c: Cmd) {
        let Some(site) = self.last else {
            return match c {
                Cmd::Play(None) => self.play_pause(),
                c if self.bar_mixed(&c) => {}
                c => self.send(c),
            };
        };
        let d = self.deck(site);
        let (at, ms) = (d.at, d.now.position_ms());
        match c {
            Cmd::Play(_) if !d.now.playing() => {
                d.now.tell(true, ms);
                d.call("play()".into());
                self.heard(site);
            }
            Cmd::Play(_) | Cmd::Pause => self.pause_site(site),
            Cmd::Next => self.step(site, at + 1),
            Cmd::Previous if at > 0 && ms < 3000 => self.step(site, at - 1),
            Cmd::Previous => self.bar(Cmd::Seek(0)),
            Cmd::Seek(ms) => {
                d.now.seek(ms);
                d.call(format!("seek({:.3})", ms as f64 / 1000.0));
            }
            Cmd::Volume(v) => {
                d.now.volume = v;
                d.call(format!("volume({v})"));
            }
            _ => {}
        }
        self.tell_sites();
    }

    pub fn pause_site(&mut self, site: Site) {
        let d = self.deck(site);
        if d.now.playing() {
            d.now.tell(false, d.now.position_ms());
            d.call("pause()".into());
            self.tell_sites();
        }
    }

    /// Silence, except for this site.
    pub fn hush(&mut self, but: Option<Site>) {
        for site in Site::ALL.into_iter().filter(|s| Some(*s) != but) {
            self.pause_site(site);
        }
    }

    pub fn tell_sites(&mut self) {
        let hidden = self.hidden();
        self.decks.iter_mut().for_each(|d| d.flush(hidden));
    }

    /// Something other than Spotify plays now, which silences the rest.
    fn heard(&mut self, site: Site) {
        self.last = Some(site);
        self.hush(Some(site));
        if self.now.playing() && self.now.active {
            self.send(Cmd::Pause);
        }
        self.show_tip();
    }

    /// Plays number `to` of what the site is playing.
    fn step(&mut self, site: Site, to: usize) {
        if let Some(m) = &self.mixed {
            return if to == m.at + 1 { self.next_mixed(false) } else { self.play_mixed(to) };
        }
        if let Some(t) = self.deck(site).tracks.get(to) {
            let script = format!("load('{}')", split(&t.uri).1);
            self.start_song(site, to, script);
        }
    }

    /// The song that is `n` after this one.
    pub fn step_by(&mut self, site: Site, n: usize) {
        self.step(site, self.decks[site as usize].at + n);
    }

    pub fn start_song(&mut self, site: Site, to: usize, script: String) {
        let d = self.deck(site);
        let Some(t) = d.tracks.get(to).cloned() else { return };
        d.at = to;
        // Only the last song asked for counts.
        d.todo.retain(|c| !["load(", "mix(", "play(", "pause(", "seek("].iter().any(|s| c.starts_with(s)));
        d.call(script);
        d.now.upcoming = d.tracks[to + 1..].to_vec();
        d.now.track = Some(t);
        d.now.tell(true, 0);
        self.heard(site);
        self.tell_sites();
    }

    /// Plays the list `key` from song `i` on, which `script` starts.
    pub fn play_list(&mut self, site: Site, key: &str, i: usize, script: String) {
        let Some(l) = self.lists.get(key) else { return };
        let name = l.head.as_ref().map_or(site.name().to_owned(), |h| h.name.clone());
        let tracks = l.tracks.clone();
        self.mixed = None;
        let d = self.deck(site);
        (d.tracks, d.now.context) = (tracks, Link { name, uri: key.into() });
        self.start_song(site, i, script);
    }

    /// The same with the song itself.
    pub fn play_song(&mut self, site: Site, key: &str, i: usize) {
        if let Some(t) = self.lists.get(key).and_then(|l| l.tracks.get(i)) {
            let script = format!("load('{}')", split(&t.uri).1);
            self.play_list(site, key, i, script);
        }
    }

    /// Plays a playlist, channel or mix, once it has been read.
    pub fn play_item(&mut self, site: Site, uri: &str) {
        if self.last == Some(site) && self.current().context.uri == uri && self.current().track.is_some() {
            self.bar(Cmd::Play(None));
        } else if uri.starts_with(MIX) {
            self.play_mix(uri);
        } else if self.lists.get(uri).is_some_and(|l| !l.tracks.is_empty()) {
            self.play_song(site, uri, 0);
        } else {
            self.start = Some(uri.into());
            self.want(uri);
        }
    }

    /// A list of a site was read, or more of it.
    pub fn site_list(&mut self, key: &str) {
        let (Some(site), Some(l)) = (Site::of(key), self.lists.get(key)) else { return };
        let (tracks, failed) = (l.tracks.clone(), l.error.clone());
        if self.start.as_deref() == Some(key) && (failed.is_some() || !tracks.is_empty()) {
            self.start = None;
            match failed {
                Some(e) => self.out().send(Msg::Error(e)),
                None => self.play_song(site, key, 0),
            }
        } else if self.deck(site).now.context.uri == key {
            self.deck(site).follow(&tracks);
        }
    }

    pub fn site_said(&mut self, ctx: &mut Context, site: Site, w: Word) {
        let ms = |s: f64| (s * 1000.0).clamp(0.0, u32::MAX as f64) as u32;
        let mixed = self.mixed.is_some();
        let d = self.deck(site);
        // While something else is wanted, times are about what was before.
        let fresh = d.todo.is_empty();
        let next = d.at + 1;
        match w {
            Word::Ready => {
                d.ready = true;
                let volume = format!("volume({})", d.now.volume);
                d.todo.insert(0, volume);
                self.tell_sites();
            }
            Word::Playing { at } => {
                d.now.tell(true, ms(at));
                self.heard(site);
            }
            Word::At { at } if fresh && d.now.playing() => d.now.tell(true, ms(at)),
            Word::Paused { at } if fresh => d.now.tell(false, ms(at)),
            Word::At { .. } | Word::Paused { .. } => {}
            Word::Length { is_long } => {
                if let Some(t) = d.now.track.as_mut().filter(|t| fresh && t.ms == 0) {
                    t.ms = ms(is_long);
                }
            }
            Word::Ended if mixed => {
                if self.last == Some(site) {
                    self.next_mixed(true);
                }
            }
            Word::Ended if next < d.tracks.len() => self.step(site, next),
            Word::Ended => d.now.tell(false, 0),
            Word::Failed { code: 153 } => self.no_site(site, "YouTube refuses to play in this app (error 153)"),
            Word::Failed { .. } => {
                let name = d.now.track.as_ref().map_or("", |t| t.name.as_str());
                ctx.toast(Some(Icon::Warning), format!("“{name}” can only be played on {}", site.name()));
                if next < d.tracks.len() { self.step(site, next) } else { d.now.tell(false, 0) }
            }
            Word::Offline => self.no_site(site, &format!("{} cannot be reached", site.name())),
            Word::Focus => d.view.unfocus(),
            Word::Mix { id, ids } => self.mix_known(&id, ids),
            Word::Sounds { list, sounds, done } => self.sounds_known(&list, sounds, done),
        }
        self.show_tip();
    }

    /// Back to nothing playing. The next song starts with a new page.
    pub fn no_site(&mut self, site: Site, why: &str) {
        let d = self.deck(site);
        d.view.close();
        d.todo.clear();
        (d.ready, d.now.track) = (false, None);
        d.now.tell(false, 0);
        let place = std::mem::take(&mut d.view.place);
        if self.last == Some(site) {
            (self.last, self.mixed) = (None, None);
        }
        for (k, l) in &mut self.lists {
            if Site::of(k) == Some(site) && l.loading {
                (l.loading, l.error) = (false, Some(why.into()));
            }
        }
        self.out().send(Msg::Error(why.into()));
        if place == Place::Screen {
            self.out().send(Msg::Video(Place::Page));
        }
    }

    /// The large picture on the page with what is playing.
    pub fn large_picture(&self, page: Rect) -> Rect {
        let left = Rect { min: page.min, max: vec2(page.max.x - self.beside(page), page.max.y) };
        let (shape, least, share) = if self.last == Some(Site::YouTube) { (9.0 / 16.0, self.least() * 16.0 / 9.0, 1.0) } else { (1.0, 80.0, 0.8) };
        let w = (left.width() * share).min((left.height() - 110.0) / shape).max(least);
        Rect::from_center_size(vec2(left.center().x, left.min.y + 10.0 + w * shape * 0.5), vec2(w, w * shape))
    }

    /// Width of what is next to it.
    pub fn beside(&self, page: Rect) -> f32 {
        if page.width() > 680.0 { (page.width() * 0.34).clamp(260.0, 360.0) + 20.0 } else { 0.0 }
    }

    /// YouTube wants its player to be at least 200 real pixels high.
    fn least(&self) -> f32 {
        200.0 / self.settings.look.size.min(1.0)
    }

    /// Where YouTube's player is: large on the page with what is playing, and in the corner of other
    /// pages while it plays. SoundCloud's is only heard.
    pub fn player_place(&self, page: Rect) -> Option<Rect> {
        let d = &self.decks[Site::YouTube as usize];
        d.now.track.as_ref().filter(|_| d.view.place != Place::Popped)?;
        if self.route == Route::Playing && self.last == Some(Site::YouTube) {
            return Some(self.large_picture(page));
        }
        let size = vec2(self.least() * 16.0 / 9.0, self.least());
        d.now.playing().then(|| Rect::from_min_size(page.max - size - Vec2::splat(8.0), size))
    }

    /// Where it is instead when it should fill the screen, or `room` in the window. It stays there while
    /// it is paused.
    pub fn filled(&self, screen: Rect, room: Rect) -> Option<Rect> {
        let d = &self.decks[Site::YouTube as usize];
        d.now.track.as_ref().filter(|_| self.last == Some(Site::YouTube))?;
        match d.view.place {
            Place::Screen => Some(screen),
            Place::Window => Some(room),
            Place::Page | Place::Popped => None,
        }
    }

    /// Puts the video somewhere else.
    pub fn video_to(&mut self, to: Place) {
        let window = self.window.clone();
        let v = &mut self.deck(Site::YouTube).view;
        v.place = to;
        let Some(w) = window else { return };
        if to != Place::Popped && v.popped() {
            v.unpop(&w);
            // Nobody sees it in there.
            if self.hidden() || w.is_minimized() == Some(true) {
                self.pause_site(Site::YouTube);
            }
        }
        if w.fullscreen().is_some() != (to == Place::Screen) {
            w.set_fullscreen((to == Place::Screen).then_some(Fullscreen::Borderless(None)));
        }
    }

    /// Another page was asked for, which the video must not cover.
    pub fn uncover(&mut self) {
        let v = &mut self.deck(Site::YouTube).view;
        if v.place == Place::Window {
            v.place = Place::Page;
        }
    }

    /// Room below other pages, so that nothing stays under the video.
    pub fn below_page(&self, page: Rect) -> f32 {
        self.player_place(page).filter(|_| self.route != Route::Playing).map_or(0.0, |v| v.height() + 16.0)
    }

    /// Puts the players over their places in the window. `room` is what the video may fill.
    pub fn place_sites(&mut self, ctx: &mut Context, page: Rect, room: Rect) {
        let Some(w) = self.window.clone() else { return };
        // They cover everything drawn there, so they make room for menus and dialogs.
        // shortcut: hints over them are covered, until web pages can be drawn as pictures.
        let free = !ctx.any_popup_open() && self.creating.is_none();
        let (px, dark) = (|v: f32| (v * ctx.pixels_per_point).round() as i32, self.settings.look.dark);
        for site in Site::ALL {
            let place = self.filled(ctx.screen, room).or_else(|| self.player_place(page)).filter(|_| free);
            let d = self.deck(site);
            if ctx.input.pressed && !d.view.popped() {
                d.view.unfocus();
            }
            let now = match site {
                Site::YouTube => place.map(|r| [px(r.min.x), px(r.min.y), px(r.width()), px(r.height())]),
                // Outside of the window: a page that is switched off does not begin to play.
                Site::SoundCloud => (d.view.on_screen() || !d.todo.is_empty()).then_some([-2000, 0, 480, 270]),
            };
            let pop = d.view.place == Place::Popped && d.now.track.is_some();
            if let Err(e) = if pop { d.view.pop(&w, dark) } else { d.view.show(&w, now, dark) } {
                self.no_site(site, &format!("{}'s player could not be opened: {e}", site.name()));
            }
        }
        self.tell_sites();
    }

    /// A playlist, channel, mix, search or link of a site.
    pub fn site_item(&mut self, ui: &mut Ui, site: Site, uri: &str) {
        let kind = uri.split(':').nth(1).unwrap_or("").to_owned();
        self.want(uri);
        if let Some(words) = uri.strip_prefix(FIND) {
            ui.heading(&format!("“{words}” on YouTube"));
        } else if let Some(h) = self.lists.get(uri).and_then(|l| l.head.clone()) {
            let label = match kind.as_str() {
                "mix" => "YouTube mix",
                "channel" => "Channel",
                "playlist" => "Playlist",
                _ if h.round() => "Artist",
                _ => "SoundCloud",
            };
            self.header(ui, &h, label, uri);
        }
        let cards = self.lists.get(uri).map(|l| l.cards.clone()).unwrap_or_default();
        if !cards.is_empty() {
            self.shelf(ui, "yt-cards", if kind == "find" { "Playlists and channels" } else { "Playlists" }, uri, &cards);
        }
        if !cards.is_empty() && self.lists.get(uri).is_some_and(|l| !l.tracks.is_empty()) {
            ui.space(6.0);
            ui.subheading("Videos");
        }
        self.site_songs(ui, site, uri);
        if self.lists.get(uri).is_some_and(|l| !l.empty_yet() && !l.loading && l.tracks.is_empty() && l.cards.is_empty() && l.error.is_none()) {
            match site {
                Site::SoundCloud => self.not_there(ui, uri),
                Site::YouTube => drop(ui.secondary("Nothing found.")),
            }
        }
        self.source(ui, site);
    }

    pub fn source(&mut self, ui: &mut Ui, site: Site) {
        ui.space(14.0);
        ui.horizontal(|ui| match site {
            Site::YouTube => {
                ui.caption("Videos, pictures and names come from");
                ui.hyperlink("YouTube", "https://www.youtube.com");
                ui.hyperlink("Terms", "https://www.youtube.com/t/terms");
                ui.hyperlink("Privacy", "https://policies.google.com/privacy");
            }
            Site::SoundCloud => {
                ui.caption("Music, pictures and names come from");
                ui.hyperlink("SoundCloud", "https://soundcloud.com");
            }
        });
    }

    /// The songs of the list `key`. Only visible rows are drawn.
    pub fn site_songs(&mut self, ui: &mut Ui, site: Site, key: &str) {
        let n = self.lists.get(key).map_or(0, |l| l.tracks.len());
        let (h, w) = (self.site_row_height(), ui.available_width());
        let area = ui.allocate(vec2(w, n as f32 * h));
        for i in 0..n {
            let r = rect(area.min.x, area.min.y + i as f32 * h, w, h);
            if r.intersects(&ui.clip) {
                // The heart of a row before may have taken it out.
                let Some(t) = self.lists.get(key).and_then(|l| l.tracks.get(i)).cloned() else { break };
                if self.site_row(ui, r, i, &t) {
                    self.play_song(site, key, i);
                }
            }
        }
        if area.max.y < ui.clip.max.y + 600.0 {
            self.more(key);
        }
        self.list_end(ui, key);
    }

    pub fn site_row_height(&self) -> f32 {
        (60.0 * self.settings.look.density.scale()).round()
    }

    /// One song. Returns `true` when it should be played.
    pub fn site_row(&mut self, ui: &mut Ui, r: Rect, i: usize, t: &Track) -> bool {
        let id = ui.make_id(("site-song", i, &t.uri));
        let row = ui.interact(id, r, Sense::Click);
        ui.ctx.focusable(id);
        if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r) {
            n.label(t.name.as_str());
        }
        let video = Site::of(&t.uri) == Some(Site::YouTube);
        let current = self.last.is_some() && self.current().track.as_ref().is_some_and(|n| n.uri == t.uri);
        let (over, accent, corner) = (over(ui, r) || row.held, ui.ctx.theme.accent, self.corner(80.0));
        let (c, c2, fill) = (ui.surface.text_color(), ui.surface.secondary_color(), ui.surface.fill_color());
        if current || over {
            ui.painter().fill(r.shrink2(vec2(0.0, 1.0)), corner, if current { accent.alpha(0.14) } else { fill.fade(0.7) });
        }
        let y = r.center().y;
        let size = r.height() - 12.0;
        let pic = rect(r.min.x + 8.0, y - size * 0.5, if video { size * 16.0 / 9.0 } else { size }, size);
        self.cover(ui, pic, &t.cover, self.corner(size), Icon::Music);
        let (x, right) = (pic.max.x + 14.0, r.max.x - 162.0);
        put(ui, x, y - 9.0, &t.name, TextStyle::new(14.0).weight(Weight::Medium), if current { accent } else { c }, right - x);
        put(ui, x, y + 10.0, &names(&t.artists), TextStyle::new(12.5), c2, right - x);
        let l = ui.layout_text(&length(t), &TextStyle::new(12.5));
        ui.painter().text(vec2(r.max.x - 76.0 - l.size.x, y - l.size.y * 0.5), &l, c2);
        ui.focus_ring(id, r, corner);
        if row.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        if over || self.heart(&t.uri) == Some(true) {
            self.heart_at(ui, id.with("heart"), vec2(r.max.x - 142.0, y), 16.0, &t.uri);
        }
        if over {
            if video && icon_at(ui, id.with("mix"), vec2(r.max.x - 52.0, y), 16.0, Icon::Sparkles, "Mix from this", false).clicked {
                self.play_mix(&format!("{MIX}{}", split(&t.uri).1));
            }
            // SoundCloud's songs are played by number; their page is noted as the album.
            let page = page_address(if video { &t.uri } else { &t.album.uri });
            if icon_at(ui, id.with("open"), vec2(r.max.x - 22.0, y), 15.0, Icon::Share, if video { "Open on YouTube" } else { "Open on SoundCloud" }, false).clicked {
                ui.ctx.host_commands.push(HostCommand::OpenUrl(page));
            }
        }
        row.clicked
    }
}

/// Videos are wide: the part of `r` for their picture.
pub fn frame(r: Rect, uri: &str) -> Rect {
    if Site::of(uri) != Some(Site::YouTube) {
        return r;
    }
    let w = r.width().min(r.height() * 16.0 / 9.0);
    Rect::from_center_size(r.center(), vec2(w, w * 9.0 / 16.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pages_are_understood() {
        let said = |s: &str| serde_json::from_str::<Word>(s).ok();
        assert_eq!(said(r#"{"is":"playing","at":1.5}"#), Some(Word::Playing { at: 1.5 }));
        assert_eq!(said(r#"{"is":"failed","code":150}"#), Some(Word::Failed { code: 150 }));
        assert_eq!(said(r#"{"is":"ready"}"#), Some(Word::Ready));
        assert_eq!(said(r#"{"is":"sounds","list":"a","sounds":null}"#), Some(Word::Sounds { list: "a".into(), sounds: None, done: false }));
        assert_eq!((said("playing"), said(r#"{"is":"at","at":null}"#)), (None, None));
    }

    #[test]
    fn pictures_keep_their_shape() {
        let r = rect(0.0, 0.0, 64.0, 64.0);
        assert_eq!((frame(r, "spotify:track:x"), frame(r, "soundcloud:track:1")), (r, r));
        assert_eq!(frame(r, "youtube:video:x"), rect(0.0, 14.0, 64.0, 36.0));
    }
}
