//! The window: its frame, sidebar, top row, pages and the player bar.

use crate::Msg;
use crate::api::Job;
use crate::app::{Route, Tonearm};
use crate::deck::{Place, Site};
use crate::lyrics::Lyrics;
use crate::model::{DJ, Card, is_talk, names, page_address, split};
use crate::parts::{WHOLE, albums_of, clock, entered, fit, icon_at, kind_icon, play_at, put, semibold, word_at};
use crate::player::{Cmd, Repeat};
use crate::settings::Backdrop;
use rust_glass::context::{Cursor, HostCommand};
use rust_glass::prelude::*;
use rust_glass::widgets::scroll::{scroll_offset, scroll_to, set_scroll_offset};
use rust_glass::winit;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Height of the strip at the top that moves the window.
const STRIP: f32 = 30.0;
const GAP: f32 = 10.0;

pub fn sidebar_entry(id: &str) -> (Icon, &'static str) {
    match id {
        "home" => (Icon::Home, "Home"),
        "search" => (Icon::Search, "Search"),
        "library" => (Icon::Library, "Your Library"),
        "liked" => (Icon::Heart, "Liked Songs"),
        "recents" => (Icon::Repeat, "Recently played"),
        "youtube" => (Icon::Play, "YouTube"),
        "soundcloud" => (Icon::Wave, "SoundCloud"),
        _ => (Icon::List, "Queue"),
    }
}

impl App for Tonearm {
    fn decorations(&self) -> bool {
        false
    }

    fn corner_radius(&self) -> f32 {
        12.0
    }

    fn zoom(&self) -> f32 {
        self.settings.look.size
    }

    fn host_window(&mut self, window: Arc<winit::window::Window>) {
        self.window = Some(window);
    }

    fn window_dropped(&mut self) {
        self.window = None;
    }

    fn setup(&mut self, ctx: &mut Context) {
        self.start_up(ctx);
    }

    fn file_dropped(&mut self, ctx: &mut Context, path: &std::path::Path) {
        self.dropped(ctx, path);
    }

    fn closed(&mut self) {
        self.close();
    }

    fn close_requested(&mut self, ctx: &mut Context) -> bool {
        self.may_close(ctx)
    }

    /// Messages also arrive while the window is hidden and draws nothing.
    fn woken(&mut self, ctx: &mut Context) {
        self.receive(ctx);
    }

    fn flyout(&mut self, ctx: &mut Context, _: &FrameInfo) {
        self.draw_menu(ctx);
    }

    fn flyout_closed(&mut self) {
        self.menu_closed();
    }

    fn update(&mut self, ctx: &mut Context, _: &FrameInfo) {
        self.prepare(ctx);
        self.backdrop(ctx);
        let s = ctx.screen;
        let layout = &self.settings.layout;
        let (right, top, narrow) = (layout.sidebar_right, layout.player_top, layout.sidebar_width < 120.0);
        let side_w = if narrow { 64.0 } else { layout.sidebar_width.min(s.width() * 0.4) };
        let bar_h = 76.0;
        let bar = rect(GAP, if top { STRIP } else { s.max.y - bar_h - GAP }, s.width() - 2.0 * GAP, bar_h);
        let (y0, y1) = if top { (bar.max.y + GAP, s.max.y - GAP) } else { (STRIP, bar.min.y - GAP) };
        let side = rect(if right { s.max.x - side_w - GAP } else { GAP }, y0, side_w, y1 - y0);
        let main = if right { Rect { min: vec2(GAP, y0), max: vec2(side.min.x - GAP, y1) } } else { Rect { min: vec2(side.max.x + GAP, y0), max: vec2(s.max.x - GAP, y1) } };

        self.strip(ctx);
        self.sidebar(ctx, side, narrow);
        self.top_row(ctx, rect(main.min.x, main.min.y, main.width(), 40.0));
        let page = Rect { min: vec2(main.min.x, main.min.y + 48.0), max: main.max };
        let route = self.route.clone();
        region(ctx, ("page", &route), page, |ui| self.page(ui, &route));
        self.player_bar(ctx, bar);
        self.dialogs(ctx);
        self.place_sites(ctx, page, rect(GAP, y0, s.width() - 2.0 * GAP, y1 - y0));
        self.finish(ctx);
    }
}

impl Tonearm {
    pub fn backdrop(&mut self, ctx: &mut Context) {
        let l = self.settings.look.clone();
        let (a, b) = (Color::hex(l.background.0), Color::hex(l.background_2.0));
        let screen = ctx.screen.expand(64.0);
        let address = match l.backdrop {
            Backdrop::Colors => None,
            Backdrop::Cover => self.current().track.as_ref().and_then(|t| crate::model::pick(&t.cover, 300).map(str::to_owned)),
            Backdrop::Picture => Some(l.picture.clone()).filter(|p| !p.is_empty()),
        };
        let image = address.and_then(|a| {
            let key = if l.backdrop_blur < 0.03 { a } else { format!("blur:{:.1}:{a}", l.backdrop_blur) };
            self.covers.get(&key, ctx.frame)
        });
        let shown = ctx.animate_bool(Id::new("backdrop"), image.is_some(), Tuning::SMOOTH);
        let mut p = ctx.background();
        p.gradient(screen, 0.0, a, b, vec2(0.25, 1.0));
        if let Some(i) = image {
            // Fill the window without stretching. Covers are square; other pictures are close enough
            // to the window's shape or blurred.
            let ratio = screen.height() / screen.width();
            let uv = match l.backdrop {
                Backdrop::Cover if ratio < 1.0 => rect(0.0, 0.5 - ratio * 0.5, 1.0, ratio),
                Backdrop::Cover => rect(0.5 - 0.5 / ratio, 0.0, 1.0 / ratio, 1.0),
                _ => WHOLE,
            };
            p.image(screen, 0.0, i, uv, Color::white(shown));
            p.gradient(screen, 0.0, a.alpha(l.backdrop_dim), b.alpha((l.backdrop_dim + 0.25).min(1.0)), vec2(0.25, 1.0));
        }
    }

    /// Our own window frame: moves and resizes the window, and has its three dots.
    fn strip(&mut self, ctx: &mut Context) {
        let s = ctx.screen;
        let window = self.window.clone();
        let maximized = window.as_ref().is_some_and(|w| w.is_maximized());
        let mut close = false;
        region(ctx, "strip", rect(0.0, 0.0, s.width(), STRIP), |ui| {
            let c = ui.surface.secondary_color();
            put(ui, 16.0, STRIP * 0.5 + 1.0, "Tonearm", TextStyle::new(12.0).weight(Weight::Medium), c, 200.0);
            let id = ui.make_id("move");
            let r = ui.interact(id, rect(0.0, 0.0, s.width(), STRIP), Sense::Press);
            if let Some(w) = &window {
                if r.double_clicked {
                    w.set_maximized(!maximized);
                } else if r.pressed && ui.ctx.input.pointer.is_some_and(|p| p.y > 5.0) && ui.ctx.hand_off_press() {
                    let _ = w.drag_window();
                }
            }
            let dots = [(Color::hex(0xF5BD4F), "Minimize"), (Color::hex(0x61C554), "Maximize"), (Color::hex(0xEC6A5E), "Close")];
            for (i, (color, name)) in dots.into_iter().enumerate() {
                let center = vec2(s.max.x - 62.0 + 22.0 * i as f32, STRIP * 0.5);
                let id = ui.make_id(name);
                let r = ui.interact(id, Rect::from_center_size(center, vec2(22.0, STRIP)), Sense::Click);
                if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r.rect) {
                    n.label(name);
                }
                let mut p = ui.painter();
                p.fill(Rect::from_center_size(center, Vec2::splat(if r.hovered { 13.5 } else { 11.5 })), Corner::Capsule, color);
                if r.clicked && let Some(w) = &window {
                    match i {
                        0 => w.set_minimized(true),
                        1 => w.set_maximized(!maximized),
                        _ => close = true,
                    }
                }
                r.on_hover_text(ui, name);
            }
        });
        if close {
            ctx.host_commands.push(HostCommand::Close);
        }
        if let Some(w) = window.filter(|_| !maximized) {
            self.edges(ctx, &w);
        }
    }

    fn edges(&self, ctx: &mut Context, w: &winit::window::Window) {
        use winit::window::ResizeDirection::*;
        let (s, e) = (ctx.screen, 5.0);
        let Some(p) = ctx.input.pointer.filter(|p| s.contains(*p) && !ctx.any_active()) else { return };
        let (l, r, t, b) = (p.x < e, p.x > s.max.x - e, p.y < e, p.y > s.max.y - e);
        let (dir, cursor) = match (l, r, t, b) {
            (true, _, true, _) => (NorthWest, Cursor::ResizeNwSe),
            (_, true, _, true) => (SouthEast, Cursor::ResizeNwSe),
            (_, true, true, _) => (NorthEast, Cursor::ResizeNeSw),
            (true, _, _, true) => (SouthWest, Cursor::ResizeNeSw),
            (true, ..) => (West, Cursor::ResizeHorizontal),
            (_, true, ..) => (East, Cursor::ResizeHorizontal),
            (_, _, true, _) => (North, Cursor::ResizeVertical),
            (.., true) => (South, Cursor::ResizeVertical),
            _ => return,
        };
        ctx.cursor = cursor;
        if ctx.input.pressed && ctx.hand_off_press() {
            let _ = w.drag_resize_window(dir);
        }
    }

    fn sidebar(&mut self, ctx: &mut Context, r: Rect, narrow: bool) {
        let corner = self.settings.look.corners;
        Panel::new("sidebar", r).corner(corner).padding(8.0).show(ctx, |ui| {
            ui.spacing = 2.0;
            let head = ui.allocate(vec2(ui.available_width(), 34.0));
            let c = ui.surface.text_color();
            if !narrow {
                put(ui, head.min.x + 10.0, head.center().y, "Library", semibold(15.0), c, head.width() - 50.0);
            }
            let at = if narrow { head.center() } else { vec2(head.max.x - 16.0, head.center().y) };
            let id = ui.make_id("fold");
            let icon = if narrow != self.settings.layout.sidebar_right { Icon::ChevronRight } else { Icon::ChevronLeft };
            if icon_at(ui, id, at, 14.0, icon, if narrow { "Show names" } else { "Icons only" }, false).clicked {
                self.settings.layout.sidebar_width = if narrow { 210.0 } else { 64.0 };
            }
            for s in self.settings.layout.sidebar.clone().iter().filter(|s| s.show) {
                let (icon, name) = sidebar_entry(&s.id);
                let route = Route::named(&s.id);
                let on = self.route == route;
                if self.side_row(ui, &s.id, name, on, narrow, |_, ui, r, color| {
                    ui.painter().icon(r.center(), 17.0, icon, color);
                }).clicked {
                    if route == Route::Search {
                        self.focus_search = true;
                    }
                    self.open(route);
                }
            }
            let foot = 40.0;
            if self.settings.layout.sidebar_saved && self.logged_in {
                ui.space(6.0);
                ui.separator();
                let height = ui.available_height() - foot;
                if height > 40.0 {
                    ScrollArea::new().id("saved").height(height).fade(8.0, 12.0).bar_inset(-4.0).show(ui, |ui| {
                        ui.spacing = 2.0;
                        self.saved(ui, narrow);
                    });
                }
            }
            let y = r.max.y - 8.0 - 34.0;
            let bottom = rect(r.min.x + 8.0, y, r.width() - 16.0, 34.0);
            ui.in_rect("foot", bottom, |ui| {
                if self.side_row(ui, "settings", "Settings", self.route == Route::Settings, narrow, |_, ui, r, color| {
                    ui.painter().icon(r.center(), 17.0, Icon::Gear, color);
                }).clicked {
                    self.open(Route::Settings);
                }
            });
        });
        // The edge towards the page changes the width.
        let x = if self.settings.layout.sidebar_right { r.min.x - 6.0 } else { r.max.x };
        region(ctx, "side-edge", rect(x, r.min.y + 20.0, 6.0, r.height() - 40.0), |ui| {
            let id = ui.make_id("edge");
            let e = ui.interact(id, ui.max_rect, Sense::Drag);
            if e.hovered || e.held {
                ui.ctx.cursor = Cursor::ResizeHorizontal;
            }
            if e.held && let Some(p) = e.pointer {
                let w = if self.settings.layout.sidebar_right { r.max.x - p.x } else { p.x - r.min.x };
                self.settings.layout.sidebar_width = if w < 120.0 { 64.0 } else { w.clamp(150.0, 360.0) };
            }
        });
    }

    pub fn side_row(&mut self, ui: &mut Ui, id: &str, name: &str, on: bool, narrow: bool, picture: impl FnOnce(&mut Self, &mut Ui, Rect, Color)) -> Response {
        let w = ui.available_width();
        let h = (34.0 * self.settings.look.density.scale()).round();
        let r = ui.allocate(vec2(w, h));
        let id = ui.make_id(("row", id));
        let resp = ui.interact(id, r, Sense::Click);
        if !r.intersects(&ui.clip) {
            return resp;
        }
        ui.ctx.focusable(id);
        if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r) {
            n.label(name);
        }
        let t = ui.ctx.animate(id.with("h"), if on { 1.0 } else if resp.hovered { 0.5 } else { 0.0 }, Tuning::SNAP);
        if resp.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        let corner = self.corner(90.0);
        let fill = ui.surface.strong_fill_color().fade(t);
        ui.painter().fill(r, corner, fill);
        let color = ui.surface.secondary_color().lerp(ui.surface.text_color(), t.max(0.4));
        let size = h - 8.0;
        let pic = Rect::from_min_size(vec2(if narrow { r.center().x - size * 0.5 } else { r.min.x + 6.0 }, r.min.y + 4.0), Vec2::splat(size));
        picture(self, ui, pic, color);
        if !narrow {
            put(ui, pic.max.x + 9.0, r.center().y, name, TextStyle::new(13.0).weight(Weight::Medium), color, r.max.x - pic.max.x - 16.0);
        }
        ui.focus_ring(id, r, corner);
        if narrow { resp.on_hover_text(ui, name) } else { resp }
    }

    /// The user's playlists, artists and albums.
    fn saved(&mut self, ui: &mut Ui, narrow: bool) {
        for key in ["playlists", "artists", "albums"] {
            let n = self.lists.get(key).map_or(0, |l| l.cards.len());
            for i in 0..n {
                let c = self.lists[key].cards[i].clone();
                let on = self.route == Route::Item(c.uri.clone());
                let r = self.side_row(ui, &c.uri, &c.name, on, narrow, |s, ui, r, _| {
                    let corner = if c.round() { Corner::Capsule } else { Corner::Radius(s.corner(40.0)) };
                    s.cover(ui, r, &c.cover, corner, kind_icon(&c.uri));
                });
                if r.clicked {
                    self.open_uri(&c.uri);
                }
                self.card_menu(ui, &r, &c);
            }
            if ui.next_pos().y < ui.clip.max.y + 200.0 {
                self.more(key);
            }
        }
    }

    fn top_row(&mut self, ctx: &mut Context, r: Rect) {
        region(ctx, "top", r, |ui| {
            let y = r.center().y;
            for (i, (icon, name)) in [(Icon::ChevronLeft, "Back"), (Icon::ChevronRight, "Forward")].into_iter().enumerate() {
                let id = ui.make_id(name);
                let can = self.can_go(i == 0);
                let at = vec2(r.min.x + 18.0 + 32.0 * i as f32, y);
                ui.add_enabled(can, |ui| {
                    if icon_at(ui, id, at, 16.0, icon, name, false).clicked {
                        self.go(i == 0);
                    }
                });
            }
            let site = self.site_here();
            if self.logged_in || site.is_some() {
                let hint = match site {
                    Some(Site::YouTube) => "Search YouTube, then press Enter",
                    Some(Site::SoundCloud) => "Paste a SoundCloud link or type an artist's name",
                    None => "Search Spotify, YouTube and SoundCloud",
                };
                let w = (r.width() - 220.0).clamp(160.0, 420.0);
                let field = rect(r.center().x - w * 0.5, r.min.y + 3.0, w, 34.0);
                let mut query = std::mem::take(&mut self.query);
                let e = ui.in_rect("search", field, |ui| ui.add(TextEdit::new(&mut query).hint(hint).search().width(w)));
                self.query = query;
                self.typing |= e.focused;
                // The last searches are on the search page.
                if e.focused && !self.in_search && self.route == Route::Home {
                    if self.query.is_empty() {
                        self.words.clear();
                    }
                    self.open(Route::Search);
                }
                self.in_search = e.focused;
                if std::mem::take(&mut self.focus_search) {
                    ui.ctx.set_focus(Some(e.id));
                }
                let enter = entered(ui, &e);
                // Searches on YouTube are few, so there it waits for Enter.
                if enter || e.changed && site.is_none() {
                    self.search(enter);
                }
            }
            if let Some(me) = self.me.clone() {
                let pic = Rect::from_center_size(vec2(r.max.x - 20.0, y), Vec2::splat(30.0));
                self.cover(ui, pic, &me.cover, Corner::Capsule, Icon::User);
                let id = ui.make_id("me");
                let b = ui.interact(id, pic, Sense::Click);
                if b.hovered {
                    ui.ctx.cursor = Cursor::Pointer;
                }
                if b.on_hover_text(ui, &me.name).clicked {
                    self.open(Route::Settings);
                }
            }
        });
    }

    fn page(&mut self, ui: &mut Ui, route: &Route) {
        ui.spacing = 10.0;
        match route {
            Route::Playing => return self.playing_page(ui),
            Route::Lyrics => return self.lyrics_page(ui),
            Route::Setup => return self.setup_page(ui),
            _ => {}
        }
        let below = 24.0 + self.below_page(ui.max_rect);
        ScrollArea::new().fade(6.0, 18.0).insets(4.0, below).show(ui, |ui| match route {
            Route::Home => self.home(ui),
            Route::Search => self.search_page(ui),
            Route::Library => self.library(ui),
            Route::Liked => {
                let total = self.lists.get("liked").map_or(0, |l| l.total) + self.liked.len();
                let card = Card { uri: "liked".into(), name: "Liked Songs".into(), sub: self.me.as_ref().map(|m| m.name.clone()).unwrap_or_default(), total: total as u32, ..Card::default() };
                self.header(ui, &card, "Playlist", "liked");
                self.songs(ui, "liked", usize::MAX);
            }
            Route::Recents => {
                ui.heading("Recently played");
                self.songs(ui, "recents", usize::MAX);
            }
            Route::Queue => self.queue(ui),
            Route::Settings => self.settings_page(ui),
            Route::Site(Site::YouTube) => self.tube_page(ui),
            Route::Site(Site::SoundCloud) => self.cloud_page(ui),
            Route::Item(uri) => match Site::of(uri) {
                Some(site) => self.site_item(ui, site, uri),
                None => self.item(ui, uri),
            },
            Route::Playing | Route::Lyrics | Route::Setup => {}
        });
    }

    fn cards_of(&self, key: &str) -> Vec<Card> {
        self.lists.get(key).map(|l| l.cards.iter().take(30).cloned().collect()).unwrap_or_default()
    }

    fn home(&mut self, ui: &mut Ui) {
        let hello = match local_hour() {
            5..=11 => "Good morning",
            12..=17 => "Good afternoon",
            _ => "Good evening",
        };
        ui.heading(hello);
        self.tiles(ui);
        let recent = self.lists.get("recents").map(|l| albums_of(&l.tracks)).unwrap_or_default();
        self.shelf(ui, "recents", "Recently played", "recents", &recent);
        let cards = self.cards_of("top-artists");
        self.shelf(ui, "top-artists", "Your artists this month", "top-artists", &cards);
        let cards = self.cards_of("albums");
        self.shelf(ui, "albums", "Your albums", "albums", &cards);
        if self.lists.get("top-tracks").is_some_and(|l| !l.tracks.is_empty()) {
            ui.space(6.0);
            ui.subheading("On repeat");
            self.songs(ui, "top-tracks", 10);
        }
        attribution(ui);
    }

    /// Liked songs and the first playlists as small tiles.
    fn tiles(&mut self, ui: &mut Ui) {
        let mut cards = vec![Card { uri: "liked".into(), name: "Liked Songs".into(), ..Card::default() }];
        cards.extend(self.cards_of("playlists").into_iter().take(7));
        let w = ui.available_width();
        let columns = (w / 230.0).floor().clamp(1.0, 4.0) as usize;
        let rows = cards.len().div_ceil(columns).min(2);
        let (cw, ch) = ((w - 8.0 * (columns - 1) as f32) / columns as f32, 52.0);
        let area = ui.allocate(vec2(w, rows as f32 * (ch + 8.0) - 8.0));
        for (i, c) in cards.iter().take(rows * columns).enumerate() {
            let r = rect(area.min.x + (i % columns) as f32 * (cw + 8.0), area.min.y + (i / columns) as f32 * (ch + 8.0), cw, ch);
            let id = ui.make_id(("tile", &c.uri));
            let resp = ui.interact(id, r, Sense::Click);
            let over = ui.ctx.input.pointer.is_some_and(|p| r.contains(p) && ui.clip.contains(p));
            let h = ui.ctx.animate_bool(id.with("h"), over, Tuning::SNAP);
            let (fill, color) = (ui.surface.fill_color().fade(0.7 + 0.5 * h), ui.surface.text_color());
            let corner = self.corner(100.0);
            ui.painter().fill(r, corner, fill);
            let pic = Rect::from_min_size(r.min, Vec2::splat(ch));
            self.list_cover(ui, pic, c, corner);
            put(ui, pic.max.x + 12.0, r.center().y, &c.name, semibold(13.0), color, cw - ch - 64.0);
            let playing = self.is_playing_list(&c.uri);
            if (over || playing) && play_at(ui, id.with("play"), vec2(r.max.x - 26.0, r.center().y), 32.0, playing).clicked {
                self.play_or_pause(&c.uri);
            }
            if resp.hovered {
                ui.ctx.cursor = Cursor::Pointer;
            }
            if resp.clicked {
                if c.uri == "liked" { self.open(Route::Liked) } else { self.open_uri(&c.uri) }
            }
        }
    }

    /// The cover of a list; Liked Songs has none of its own.
    fn list_cover(&mut self, ui: &mut Ui, r: Rect, c: &Card, corner: f32) {
        if c.uri == "liked" {
            let accent = ui.ctx.theme.accent;
            let mut p = ui.painter();
            p.gradient(r, corner, accent, accent.lerp(Color::BLACK, 0.55), vec2(0.6, 1.0));
            p.icon(r.center(), r.width() * 0.42, Icon::Heart, Color::WHITE);
        } else if c.round() {
            self.cover(ui, r, &c.cover, Corner::Capsule, Icon::User);
        } else {
            self.cover(ui, r, &c.cover, corner, kind_icon(&c.uri));
        }
    }

    /// Large cover, name and buttons at the top of a list.
    pub fn header(&mut self, ui: &mut Ui, card: &Card, kind: &str, key: &str) {
        let w = ui.available_width();
        let size = (w * 0.24).clamp(110.0, 190.0);
        let area = ui.allocate(vec2(w, size));
        let pic = Rect::from_min_size(area.min, Vec2::splat(size));
        let corner = if card.round() { Corner::Capsule } else { Corner::Radius(self.corner(size)) };
        ui.painter().shadow(pic.translate(vec2(0.0, 8.0)), corner, 18.0, Color::black(0.35));
        self.list_cover(ui, pic, card, self.corner(size));
        let x = pic.max.x + 24.0;
        let room = area.max.x - x;
        let (c, c2) = (ui.surface.text_color(), ui.surface.secondary_color());
        let mut title = 40.0;
        while title > 22.0 && ui.layout_text(&card.name, &TextStyle::new(title).weight(Weight::Bold)).size.x > room {
            title -= 3.0;
        }
        let mid = area.center().y;
        put(ui, x, mid - 38.0, kind, semibold(12.0), c2, room);
        put(ui, x, mid - 6.0, &card.name, TextStyle::new(title).weight(Weight::Bold), c, room);
        let mut facts = vec![];
        if !card.round() && !card.sub.is_empty() {
            facts.push(card.sub.clone());
        }
        if !card.about.is_empty() {
            facts.push(card.about.clone());
        }
        if card.total > 0 {
            facts.push(format!("{} {}", card.total, if Site::of(&card.uri) == Some(Site::YouTube) { "videos" } else { "songs" }));
        }
        put(ui, x, mid + 28.0, &facts.join(" · "), TextStyle::new(13.0), c2, room);

        ui.space(4.0);
        let row = ui.allocate(vec2(w, 48.0));
        let y = row.center().y;
        let id = ui.make_id(("header", &card.uri));
        let playing = self.is_playing_list(&card.uri);
        if play_at(ui, id.with("play"), vec2(row.min.x + 24.0, y), 46.0, playing).clicked {
            if playing {
                self.bar(Cmd::Pause);
            } else if card.uri == "liked" {
                self.play_from(key, None);
            } else {
                self.play_uri(&card.uri);
            }
        }
        if Site::of(&card.uri) == Some(Site::SoundCloud) {
            let kept = self.is_kept(&card.uri);
            if icon_at(ui, id.with("keep"), vec2(row.min.x + 74.0, y), 19.0, Icon::Heart, if kept { "Remove from the SoundCloud page" } else { "Keep on the SoundCloud page" }, kept).clicked {
                self.keep(&card.uri, !kept);
            }
        }
        if Site::of(&card.uri).is_some() {
            let mut more = icon_at(ui, id.with("more"), vec2(row.min.x + if Site::of(&card.uri) == Some(Site::YouTube) { 74.0 } else { 114.0 }, y), 19.0, Icon::Ellipsis, "More", false);
            more.secondary_clicked = more.clicked;
            return self.card_menu(ui, &more, card);
        }
        if icon_at(ui, id.with("shuffle"), vec2(row.min.x + 74.0, y), 19.0, Icon::Shuffle, "Shuffle", self.now.shuffle).clicked {
            self.send(Cmd::Shuffle(!self.now.shuffle));
        }
        let mut x = row.min.x + 114.0;
        if card.uri.starts_with("spotify:") && !card.mine {
            self.heart_at(ui, id.with("heart"), vec2(x, y), 19.0, &card.uri);
            x += 40.0;
        }
        if card.uri.starts_with("spotify:") {
            let mut more = icon_at(ui, id.with("more"), vec2(x, y), 19.0, Icon::Ellipsis, "More", false);
            more.secondary_clicked = more.clicked;
            self.card_menu(ui, &more, card);
        }
    }

    fn item(&mut self, ui: &mut Ui, uri: &str) {
        let (kind, id) = split(uri);
        let (kind, id) = (kind.to_owned(), id.to_owned());
        let key = format!("{kind}:{id}");
        // The name and cover are often known from the page before.
        let known = || ["playlists", "albums", "artists", "top-artists"].iter().find_map(|k| self.lists.get(*k)?.cards.iter().find(|c| c.uri == uri).cloned());
        let head = self.lists.get(&key).and_then(|l| l.head.clone()).or_else(known);
        let label = match kind.as_str() {
            "artist" => "Artist",
            "album" => "Album",
            _ => "Playlist",
        };
        if let Some(h) = &head {
            self.header(ui, h, label, &key);
        } else if kind == "track" {
            ui.heading("Song");
        }
        if kind == "artist" {
            let songs = head.map(|h| format!("songs-by:{}", h.name)).unwrap_or_default();
            if self.lists.get(&songs).is_some_and(|l| !l.tracks.is_empty()) {
                ui.subheading("Songs");
                self.songs(ui, &songs, 10);
            }
            for (id2, title) in [("album", "Albums"), ("single", "Singles and EPs")] {
                let key = format!("releases:{id2}:{id}");
                let cards = self.lists.get(&key).map(|l| l.cards.clone()).unwrap_or_default();
                self.shelf(ui, if id2 == "album" { "albums" } else { "singles" }, title, &key, &cards);
                self.more(&key);
            }
            self.list_end(ui, &key);
        } else {
            self.songs(ui, &key, usize::MAX);
            let hidden = self.lists.get(&key).is_some_and(|l| !l.empty_yet() && !l.loading && l.tracks.is_empty() && l.head.as_ref().is_some_and(|h| h.total > 0));
            if hidden {
                ui.secondary("Spotify does not show apps the songs of playlists that belong to someone else. Playing it works.");
            }
        }
        attribution(ui);
    }

    fn library(&mut self, ui: &mut Ui) {
        let w = ui.available_width();
        let row = ui.allocate(vec2(w, 36.0));
        let c = ui.surface.text_color();
        put(ui, row.min.x, row.center().y, "Your Library", TextStyle::new(24.0).weight(Weight::Bold), c, w - 140.0);
        ui.in_rect("create", rect(row.max.x - 112.0, row.min.y, 112.0, 36.0), |ui| {
            if ui.add(Button::new("New playlist").small()).clicked {
                self.creating = Some(String::new());
            }
        });
        ui.horizontal(|ui| {
            ui.add(Segmented::new(&mut self.library_tab, &["Playlists", "Albums", "Artists"]).fit());
            let e = ui.add(TextEdit::new(&mut self.filter).hint("Filter").width(180.0));
            self.typing |= e.focused;
        });
        ui.space(2.0);
        let key = ["playlists", "albums", "artists"][self.library_tab.min(2)];
        self.grid(ui, key);
        if self.lists.get(key).is_some_and(|l| !l.empty_yet() && !l.loading && l.cards.is_empty() && l.error.is_none()) {
            ui.secondary("Nothing saved here yet.");
        }
        attribution(ui);
    }

    fn search_page(&mut self, ui: &mut Ui) {
        if self.words.is_empty() {
            ui.heading("Search");
            ui.secondary("Finds songs on Spotify, YouTube and SoundCloud. You can also paste a link from any of them.");
            self.recent_searches(ui);
            let cards = self.cards_of("top-artists");
            self.want("top-artists");
            self.shelf(ui, "ideas", "Maybe one of these", "top-artists", &cards);
            return;
        }
        let words = self.words.clone();
        ui.heading(&format!("“{words}”"));
        ui.add(Segmented::new(&mut self.search_tab, &["All", "Songs", "Artists", "Albums", "Playlists", "YouTube", "SoundCloud"]).fit());
        ui.space(2.0);
        if let Some(site) = self.search_tab.checked_sub(5).and_then(|i| Site::ALL.get(i)) {
            self.found_on(ui, *site, &words, usize::MAX);
            return self.source(ui, *site);
        }
        let kind = ["", "track", "artist", "album", "playlist"][self.search_tab.min(4)];
        if kind.is_empty() {
            let key = format!("find:{words}");
            self.found_everywhere(ui, &words);
            let cards = self.lists.get(&key).map(|l| l.cards.clone()).unwrap_or_default();
            let of = |kind: &str| cards.iter().filter(|c| split(&c.uri).0 == kind).cloned().collect::<Vec<_>>();
            for (id, kind, title) in [("f-artists", "artist", "Artists"), ("f-albums", "album", "Albums"), ("f-playlists", "playlist", "Playlists")] {
                self.shelf(ui, id, title, &key, &of(kind));
            }
        } else {
            let key = format!("search:{kind}:{words}");
            self.want(&key);
            if kind == "track" { self.songs(ui, &key, usize::MAX) } else { self.grid(ui, &key) }
        }
        attribution(ui);
    }

    fn queue(&mut self, ui: &mut Ui) {
        ui.heading("Queue");
        let (h, w) = (self.row_height(), ui.available_width());
        if let Some(t) = self.current().track.clone() {
            ui.secondary("Now playing");
            let r = ui.allocate(vec2(w, h));
            self.song(ui, r, 0, &t, None);
        }
        let next = self.current().upcoming.clone();
        if next.is_empty() {
            ui.secondary("Nothing comes next.");
        } else {
            ui.space(6.0);
            ui.secondary("Next");
        }
        for (i, t) in next.iter().enumerate() {
            let r = ui.allocate(vec2(w, h));
            ui.cursor.y -= ui.spacing;
            if r.intersects(&ui.clip) && self.song(ui, r, i + 1, t, None) {
                self.skip_to(i + 1);
            }
        }
    }

    fn playing_page(&mut self, ui: &mut Ui) {
        let r = ui.max_rect;
        let Some(t) = self.current().track.clone() else {
            ui.heading("Nothing is playing");
            return;
        };
        let beside = self.beside(r);
        let wide = beside > 0.0;
        let left = Rect { min: r.min, max: vec2(r.max.x - beside, r.max.y) };
        let pic = self.large_picture(r);
        // The video itself has none.
        let corner = if self.last == Some(Site::YouTube) { 0.0 } else { self.corner(pic.width()) * 1.2 };
        let mut p = ui.painter();
        p.shadow(pic.translate(vec2(0.0, 14.0)), corner, 30.0, Color::black(0.45));
        self.cover(ui, pic, &t.cover, corner, Icon::Music);
        let (c, c2) = (ui.surface.text_color(), ui.surface.secondary_color());
        let l = fit(ui, &t.name, &TextStyle::new(26.0).weight(Weight::Bold), left.width() - 20.0);
        let x = left.center().x;
        ui.painter().text(vec2(x - l.size.x * 0.5, pic.max.y + 20.0), &l, c);
        let style = TextStyle::new(16.0);
        let w = ui.layout_text(&names(&t.artists), &style).size.x.min(left.width() - 20.0);
        let id = ui.make_id("artists");
        self.artist_links(ui, id, x - w * 0.5, pic.max.y + 68.0, &t.artists, style, w + 1.0);
        if !wide {
            return;
        }
        if let Some(site) = self.last {
            let page = page_address(if site == Site::YouTube { &t.uri } else { &t.album.uri });
            let place = rect(x - 90.0, pic.max.y + 88.0, 180.0, 24.0);
            ui.in_rect("source", place, |ui| ui.horizontal_centered(|ui| ui.hyperlink(&format!("Open on {}", site.name()), &page)));
        }
        let panel = Rect { min: vec2(r.max.x - beside + 20.0, r.min.y), max: r.max };
        ui.in_rect("next", panel, |ui| {
            ui.spacing = 6.0;
            ui.subheading("Playing from");
            let from = if self.current().context.name.is_empty() { t.album.name.clone() } else { self.current().context.name.clone() };
            if !from.is_empty() && ui.link(&from).clicked {
                self.open_context();
            }
            ui.space(8.0);
            ui.subheading("Next");
            let h = 48.0;
            let rows = (((ui.available_height()) / (h + 6.0)).floor().max(0.0) as usize).min(self.current().upcoming.len());
            for (i, n) in self.current().upcoming.clone().iter().take(rows).enumerate() {
                let r = ui.allocate(vec2(ui.available_width(), h));
                if self.last.is_some() || self.mixed.is_some() {
                    let id = ui.make_id(("next", i));
                    let b = ui.interact(id, r, Sense::Click);
                    if b.hovered {
                        ui.ctx.cursor = Cursor::Pointer;
                    }
                    if b.clicked {
                        self.skip_to(i + 1);
                    }
                }
                let pic = Rect::from_min_size(r.min, Vec2::splat(h));
                self.cover(ui, pic, &n.cover, self.corner(h), Icon::Music);
                put(ui, pic.max.x + 12.0, r.center().y - 9.0, &n.name, TextStyle::new(14.0).weight(Weight::Medium), c, r.width() - h - 12.0);
                put(ui, pic.max.x + 12.0, r.center().y + 10.0, &names(&n.artists), TextStyle::new(12.5), c2, r.width() - h - 12.0);
            }
        });
    }

    fn lyrics_page(&mut self, ui: &mut Ui) {
        let r = ui.max_rect;
        let c2 = ui.surface.secondary_color();
        let Some(t) = self.now.track.clone().filter(|t| !is_talk(&t.uri)) else {
            let text = if self.now.track.is_some() { "The DJ is talking" } else { "Nothing is playing" };
            let l = ui.layout_text(text, &semibold(18.0));
            return ui.painter().text_centered(r, &l, c2, 1.0);
        };
        if self.want_lyrics(&t) {
            set_scroll_offset(ui, "lyrics", Vec2::ZERO);
        }
        let lyrics = if self.lyrics.0 == t.uri { self.lyrics.1.clone() } else { Lyrics::Loading };
        let lines: Vec<(Option<u32>, String)> = match lyrics {
            Lyrics::Timed(l) => l.into_iter().map(|(ms, s)| (Some(ms), if s.is_empty() { "♪".into() } else { s })).collect(),
            Lyrics::Plain(l) => l.into_iter().map(|s| (None, s)).collect(),
            other => {
                let failed = matches!(other, Lyrics::Failed(_));
                let text = match other {
                    Lyrics::Instrumental => "This song has no words".into(),
                    Lyrics::Missing => "Nobody has added lyrics for this song yet".into(),
                    Lyrics::Failed(e) => e,
                    _ => "Looking for the lyrics…".to_owned(),
                };
                let l = ui.layout_text(&text, &semibold(18.0));
                ui.painter().text_centered(r, &l, c2, 1.0);
                let button = Rect::from_center_size(r.center() + vec2(0.0, 44.0), vec2(110.0, 34.0));
                if failed && ui.in_rect("again", button, |ui| ui.button("Try again")).clicked {
                    self.lyrics.0.clear();
                }
                return;
            }
        };

        let now = self.now.position_ms();
        let current = lines.iter().rposition(|l| l.0.is_some_and(|ms| ms <= now));
        let timed = lines[0].0.is_some();
        let (view, width) = (r.height(), (r.width() - 60.0).min(820.0));
        let style = TextStyle::new(if timed { 27.0 } else { 19.0 }).weight(if timed { Weight::Bold } else { Weight::Medium }).wrap(width);
        // Room above and below, so that the first and the last line can be where the song is.
        let (above, below, gap) = if timed { (view * 0.3, view * 0.65, 16.0) } else { (24.0, 40.0, 8.0) };
        let layouts: Vec<_> = lines.iter().map(|l| ui.layout_text(if l.1.is_empty() { " " } else { &l.1 }, &style)).collect();
        let mut end = 0.0;
        let places: Vec<(f32, f32)> = layouts.iter().map(|l| { let y = end; end += l.size.y + gap; (y, l.size.y) }).collect();

        let i = &ui.ctx.input;
        if i.pointer.is_some_and(|p| r.contains(p)) && (i.scroll.y != 0.0 || i.down) {
            self.reading = Some(Instant::now());
        }
        self.reading = self.reading.filter(|at| at.elapsed() < Duration::from_secs(4));
        if timed && self.reading.is_none() {
            let (y, h) = current.map_or((0.0, 0.0), |i| places[i]);
            let to = (above + y + h * 0.5 - view * 0.4).max(0.0);
            if (scroll_offset(ui, "lyrics").y - to).abs() > 0.5 {
                scroll_to(ui, "lyrics", vec2(0.0, to));
            }
        }
        // The next line may begin before the next frame the clock asks for.
        if self.now.playing() && let Some(next) = lines.get(current.map_or(0, |i| i + 1)).and_then(|l| l.0) {
            ui.ctx.request_repaint_after(Duration::from_millis(next.saturating_sub(now) as u64 + 5));
        }
        let mut jump = None;
        ScrollArea::new().id("lyrics").fade(40.0, 60.0).insets(above, below).show(ui, |ui| {
            let area = ui.allocate(vec2(ui.available_width(), end));
            let x = area.min.x + (area.width() - width) * 0.5;
            for (i, (l, (y, h))) in layouts.iter().zip(&places).enumerate() {
                let line = rect(x, area.min.y + y, width, *h);
                if !line.intersects(&ui.clip) {
                    continue;
                }
                let id = ui.make_id(("line", i));
                if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, line) {
                    n.label(&lines[i].1);
                }
                let mut hovered = false;
                if let Some(ms) = lines[i].0 {
                    let b = ui.interact(id, line, Sense::Click);
                    hovered = b.hovered;
                    if b.hovered {
                        ui.ctx.cursor = Cursor::Pointer;
                    }
                    if b.clicked {
                        jump = Some(ms);
                    }
                }
                let on = !timed || current == Some(i);
                let t = ui.ctx.animate(id.with("on"), if on { 1.0 } else if hovered { 0.75 } else { 0.4 }, Tuning::SMOOTH);
                let color = ui.surface.text_color().fade(t);
                ui.painter().text(line.min, l, color);
            }
            ui.space(18.0);
            ui.in_rect("source", rect(x, area.max.y + 14.0, width, 24.0), |ui| ui.horizontal(|ui| {
                ui.caption("Lyrics from");
                ui.hyperlink("LRCLIB", "https://lrclib.net");
            }));
        });
        if let Some(ms) = jump {
            self.reading = None;
            self.now.seek(ms);
            self.send(Cmd::Seek(ms));
        }
    }

    fn player_bar(&mut self, ctx: &mut Context, r: Rect) {
        let corner = self.settings.look.corners;
        Panel::new("player", r).corner(corner).padding(0.0).show(ctx, |ui| {
            let y = r.center().y;
            let (c, c2) = (ui.surface.text_color(), ui.surface.secondary_color());
            let third = (r.width() * 0.3).min(340.0);

            // What is playing.
            let track = self.current().track.clone();
            let wide = if self.last == Some(Site::YouTube) { 92.0 } else { 52.0 };
            let pic = rect(r.min.x + 12.0, y - 26.0, wide, 52.0);
            let cover = track.as_ref().map(|t| t.cover.clone()).unwrap_or_default();
            self.cover(ui, pic, &cover, self.corner(52.0), Icon::Music);
            let id = ui.make_id("cover");
            let b = ui.interact(id, pic, Sense::Click);
            if b.hovered {
                ui.ctx.cursor = Cursor::Pointer;
            }
            if b.clicked {
                self.toggle_playing();
            }
            let x = pic.max.x + 12.0;
            let room = r.min.x + third - x - 34.0;
            match &track {
                Some(t) => {
                    put(ui, x, y - 9.0, &t.name, semibold(14.0), c, room);
                    let id = ui.make_id("bar-artists");
                    self.artist_links(ui, id, x, y + 10.0, &t.artists, TextStyle::new(12.5), room);
                    let id = ui.make_id("bar-heart");
                    self.heart_at(ui, id, vec2(r.min.x + third - 14.0, y), 17.0, &t.uri);
                }
                None => {
                    put(ui, x, y - 9.0, "Nothing is playing", semibold(14.0), c, room);
                    let hint = if self.ready() { "Pick a song" } else { "The player is not ready yet" };
                    put(ui, x, y + 10.0, hint, TextStyle::new(12.5), c2, room);
                }
            }

            // Buttons.
            let shown: Vec<String> = self.settings.layout.player_center.iter().filter(|s| s.show).map(|s| s.id.clone()).collect();
            let step = 42.0;
            let left = r.center().x - step * (shown.len() - 1) as f32 * 0.5;
            for (i, what) in shown.iter().enumerate() {
                self.play_button(ui, what, vec2(left + step * i as f32, r.min.y + 26.0));
            }

            let line_w = (r.width() - 2.0 * third - 40.0).clamp(120.0, 560.0);
            self.time_line(ui, Rect::from_center_size(vec2(r.center().x, r.max.y - 18.0), vec2(line_w - 90.0, 32.0)));

            // The right end, laid out from the edge inwards.
            let shown: Vec<String> = self.settings.layout.player_right.iter().filter(|s| s.show).map(|s| s.id.clone()).collect();
            let mut x = r.max.x - 14.0;
            let video = self.last == Some(Site::YouTube);
            // The video's buttons need the room. The sidebar has the queue, the cover opens the large view.
            let tight = video && r.width() < 920.0;
            for what in shown.iter().rev() {
                if self.last.is_some() && ["lyrics", "dj"].contains(&what.as_str()) || tight && what == "queue" {
                    continue;
                }
                let id = ui.make_id(("right", what));
                match what.as_str() {
                    "expand" => {
                        if !(video && self.route == Route::Playing || tight) {
                            if icon_at(ui, id, vec2(x - 14.0, y), 17.0, Icon::ChevronUp, "Large view", self.route == Route::Playing).clicked {
                                self.toggle_playing();
                            }
                            x -= 32.0;
                        }
                        let places = [
                            (Place::Screen, Icon::Expand, "Full screen, Esc to leave"),
                            (Place::Window, Icon::ArrowsOut, "Fill the window, Esc to leave"),
                            (Place::Popped, Icon::Window, "Pop out the video"),
                        ];
                        let now = self.deck(Site::YouTube).view.place;
                        for (to, icon, name) in places.into_iter().filter(|_| video) {
                            if icon_at(ui, id.with(name), vec2(x - 14.0, y), 17.0, icon, name, now == to).clicked {
                                self.out().send(Msg::Video(if now == to { Place::Page } else { to }));
                            }
                            x -= 32.0;
                        }
                    }
                    "queue" => {
                        if icon_at(ui, id, vec2(x - 14.0, y), 17.0, Icon::List, "Queue", self.route == Route::Queue).clicked {
                            if self.route == Route::Queue { self.go(true) } else { self.open(Route::Queue) }
                        }
                        x -= 32.0;
                    }
                    "lyrics" => {
                        if icon_at(ui, id, vec2(x - 14.0, y), 17.0, Icon::Lyrics, "Lyrics", self.route == Route::Lyrics).clicked {
                            if self.route == Route::Lyrics { self.go(true) } else { self.open(Route::Lyrics) }
                        }
                        x -= 32.0;
                    }
                    "dj" => {
                        self.dj_button(ui, vec2(x - 14.0, y));
                        x -= 32.0;
                    }
                    "volume" => {
                        let w = 92.0;
                        self.volume_slider(ui, rect(x - w, y - 16.0, w, 32.0));
                        x -= w + 6.0;
                        self.mute_button(ui, vec2(x - 10.0, y));
                        x -= 30.0;
                    }
                    _ if !self.current().quality.is_empty() && x - r.center().x > line_w * 0.5 + 60.0 => {
                        let l = ui.layout_text(&self.current().quality.clone(), &TextStyle::new(11.0).weight(Weight::Medium));
                        ui.painter().text(vec2(x - l.size.x - 4.0, y - l.size.y * 0.5), &l, c2);
                        x -= l.size.x + 14.0;
                    }
                    _ => {}
                }
            }
        });
    }

    /// One of the buttons in the middle of the player.
    pub fn play_button(&mut self, ui: &mut Ui, what: &str, at: Vec2) {
        if self.last.is_some() && self.mixed.is_none() && ["shuffle", "repeat"].contains(&what) {
            return;
        }
        let id = ui.make_id(("button", what));
        match what {
            "play" => {
                if play_at(ui, id, at, 36.0, self.current().playing()).clicked {
                    self.bar(Cmd::Play(None));
                }
            }
            "previous" if icon_at(ui, id, at, 17.0, Icon::SkipBack, "Previous", false).clicked => self.bar(Cmd::Previous),
            "next" if icon_at(ui, id, at, 17.0, Icon::SkipForward, "Next", false).clicked => self.bar(Cmd::Next),
            "shuffle" if icon_at(ui, id, at, 17.0, Icon::Shuffle, "Shuffle", self.now.shuffle).clicked => self.send(Cmd::Shuffle(!self.now.shuffle)),
            "repeat" => {
                let (name, on) = match self.now.repeat {
                    Repeat::Off => ("Repeat", false),
                    Repeat::List => ("Repeating the list", true),
                    Repeat::Song => ("Repeating this song", true),
                };
                if icon_at(ui, id, at, 17.0, Icon::Repeat, name, on).clicked {
                    self.next_repeat();
                }
                if self.now.repeat == Repeat::Song {
                    let l = ui.layout_text("1", &TextStyle::new(9.0).weight(Weight::Bold));
                    let accent = ui.ctx.theme.accent;
                    ui.painter().text_centered(Rect::from_center_size(at, Vec2::splat(9.0)), &l, accent, 1.0);
                }
            }
            _ => {}
        }
    }

    /// The position in the song, with the times on both sides of `line`.
    pub fn time_line(&mut self, ui: &mut Ui, line: Rect) {
        let length = self.current().track.as_ref().map_or(0, |t| t.ms).max(1) as f32;
        let mut at = self.seeking.unwrap_or(self.current().position_ms() as f32).min(length);
        let c2 = ui.surface.secondary_color();
        for (time, x, side) in [(at as u32, line.min.x - 8.0, 1.0), (length as u32, line.max.x + 8.0, 0.0)] {
            let l = ui.layout_text(&clock(time), &TextStyle::new(11.0));
            ui.painter().text(vec2(x - l.size.x * side, line.center().y - l.size.y * 0.5), &l, c2);
        }
        let there = self.current().track.is_some();
        let s = ui.in_rect("time", line, |ui| ui.add_enabled(there, |ui| ui.add(Slider::new(&mut at, 0.0..=length).scale(0.62).width(line.width()).tracking())));
        ui.ctx.access_label(s.id, "Position in the song");
        if s.held && s.changed {
            self.seeking = Some(at);
        } else if let Some(to) = self.seeking.take_if(|_| !s.held) {
            self.seek(to as u32);
        } else if s.changed && !s.held {
            self.seek(at as u32);
        }
    }

    fn seek(&mut self, ms: u32) {
        if self.last.is_none() {
            self.now.seek(ms);
        }
        self.bar(Cmd::Seek(ms));
    }

    pub fn dj_button(&mut self, ui: &mut Ui, at: Vec2) {
        let on = self.now.context.uri == DJ;
        let name = if on { "Switch it up" } else { "Start DJ" };
        let id = ui.make_id("dj");
        if word_at(ui, id, at, 17.0, "DJ", name, on).clicked {
            self.dj();
        }
    }

    pub fn volume_slider(&mut self, ui: &mut Ui, r: Rect) {
        let mut v = self.shown_volume();
        let s = ui.in_rect("volume", r, |ui| ui.add(Slider::new(&mut v, 0.0..=100.0).scale(0.62).width(r.width() - 6.0)));
        ui.ctx.access_label(s.id, "Volume");
        // The wheel over the slider changes it too.
        let wheel = if s.hovered { ui.ctx.input.scroll.y } else { 0.0 };
        if s.changed || s.released {
            self.set_volume(v, s.released);
        } else if wheel != 0.0 {
            self.set_volume((v + wheel.signum() * 4.0).clamp(0.0, 100.0), true);
        }
    }

    pub fn mute_button(&mut self, ui: &mut Ui, at: Vec2) {
        let silent = self.shown_volume() == 0.0;
        let id = ui.make_id("mute");
        if icon_at(ui, id, at, 17.0, Icon::Volume, if silent { "Unmute" } else { "Mute" }, silent).clicked {
            self.mute();
        }
    }

    fn toggle_playing(&mut self) {
        if self.route == Route::Playing { self.go(true) } else { self.open(Route::Playing) }
    }

    fn dialogs(&mut self, ctx: &mut Context) {
        let mut open = self.creating.is_some();
        let mut name = self.creating.take().unwrap_or_default();
        let mut done = false;
        modal(ctx, Id::new("create"), &mut open, 380.0, |ui| {
            ui.subheading("New playlist");
            let e = ui.text_edit(&mut name, "Name");
            self.typing |= e.focused;
            let good = !name.trim().is_empty();
            done = entered(ui, &e) && good;
            ui.horizontal_right(|ui| {
                ui.add_enabled(good, |ui| done |= ui.prominent_button("Create").clicked);
            });
        });
        if done {
            self.job(Job::Create { name: name.trim().into() });
        } else if open {
            self.creating = Some(name);
        }
    }
}

fn attribution(ui: &mut Ui) {
    ui.space(14.0);
    ui.horizontal(|ui| {
        ui.caption("Music, covers and names come from");
        ui.hyperlink("Spotify", "https://open.spotify.com");
    });
}

fn local_hour() -> u32 {
    let mut t = unsafe { std::mem::zeroed() };
    // SAFETY: fills the struct it is given.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t) };
    t.wHour as u32
}
