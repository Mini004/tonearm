//! Small things the pages are made of: text that fits, icon buttons, covers, cards, song rows.

use crate::app::{Route, Tonearm};
use crate::deck::Site;
use crate::liked::ALL;
use crate::tube::MIX;
use crate::model::{Card, Cover, Link, Track, names, page_address, pick, split};
use crate::player::Cmd;
use crate::api::Job;
use rust_glass::context::{Cursor, HostCommand};
use rust_glass::prelude::*;
use rust_glass::text::TextLayout;
use std::rc::Rc;

pub const WHOLE: Rect = rect(0.0, 0.0, 1.0, 1.0);

/// Text in one line, shortened with "…" to fit `width`.
pub fn fit(ui: &mut Ui, text: &str, style: &TextStyle, width: f32) -> Rc<TextLayout> {
    let whole = ui.layout_text(text, style);
    if whole.size.x <= width {
        return whole;
    }
    let ends: Vec<usize> = text.char_indices().map(|c| c.0).collect();
    let (mut low, mut high) = (0, ends.len());
    while low + 1 < high {
        let mid = (low + high) / 2;
        let l = ui.layout_text(&format!("{}…", text[..ends[mid]].trim_end()), style);
        if l.size.x <= width { low = mid } else { high = mid }
    }
    ui.layout_text(&format!("{}…", text[..ends[low]].trim_end()), style)
}

/// Draws one line, centered on `y`, and returns its width.
pub fn put(ui: &mut Ui, x: f32, y: f32, text: &str, style: TextStyle, color: Color, width: f32) -> f32 {
    let l = fit(ui, text, &style, width);
    ui.painter().text(vec2(x, y - l.size.y * 0.5), &l, color);
    l.size.x
}

pub fn semibold(size: f32) -> TextStyle {
    TextStyle::new(size).weight(Weight::Semibold)
}

/// Text that acts like a link. Returns the response and the width used.
fn link(ui: &mut Ui, id: Id, x: f32, y: f32, text: &str, style: TextStyle, color: Color, width: f32) -> (Response, f32) {
    let l = fit(ui, text, &style, width);
    let r = ui.interact(id, Rect::from_min_size(vec2(x, y - l.size.y * 0.5), l.size), Sense::Click);
    if r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    let c = if r.hovered { ui.surface.text_color() } else { color };
    ui.painter().text(r.rect.min, &l, c);
    if r.hovered {
        let y = r.rect.max.y - 1.0;
        ui.painter().line(vec2(x, y), vec2(x + l.size.x, y), 1.0, c);
    }
    (r, l.size.x)
}

/// Enter was pressed in this text field. The field gives up the keyboard at that moment.
pub fn entered(ui: &mut Ui, field: &Response) -> bool {
    let id = field.id.with("had the keyboard");
    let before: bool = ui.ctx.get(id);
    ui.ctx.set(id, field.focused);
    before && !field.focused && ui.ctx.input.take_key(rust_glass::input::Key::Enter)
}

/// A flat round button with an icon. `on` paints it in the accent color.
pub fn icon_at(ui: &mut Ui, id: Id, center: Vec2, size: f32, icon: Icon, name: &str, on: bool) -> Response {
    let (r, color, scale) = knob(ui, id, center, size, name, on);
    ui.painter().icon(center, size * scale, icon, color);
    r.on_hover_text(ui, name)
}

/// The same with a short word instead of an icon.
pub fn word_at(ui: &mut Ui, id: Id, center: Vec2, size: f32, word: &str, name: &str, on: bool) -> Response {
    let (r, color, scale) = knob(ui, id, center, size, name, on);
    let l = ui.layout_text(word, &TextStyle::new(size * 0.8).weight(Weight::Bold));
    ui.painter().text_centered(r.rect, &l, color, scale);
    r.on_hover_text(ui, name)
}

/// What both have in common. Returns the color and scale for what is on it.
fn knob(ui: &mut Ui, id: Id, center: Vec2, size: f32, name: &str, on: bool) -> (Response, Color, f32) {
    let r = ui.interact(id, Rect::from_center_size(center, Vec2::splat(size * 1.75)), Sense::Click);
    ui.ctx.focusable(r.id);
    if let Some(n) = ui.access(r.id, rust_glass::accessibility::Role::Button, r.rect) {
        n.label(name);
    }
    let h = ui.ctx.animate_bool(id.with("h"), r.hovered, Tuning::SNAP);
    if r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    let color = if on { ui.ctx.theme.accent } else { ui.surface.secondary_color().lerp(ui.surface.text_color(), h) };
    let fill = ui.surface.fill_color().fade(h);
    let scale = if r.held { 0.9 } else { 1.0 };
    ui.painter().fill(r.rect, Corner::Capsule, fill);
    ui.focus_ring(r.id, r.rect, Corner::Capsule);
    (r, color, scale)
}

/// The round play button in the accent color.
pub fn play_at(ui: &mut Ui, id: Id, center: Vec2, size: f32, playing: bool) -> Response {
    let r = ui.interact(id, Rect::from_center_size(center, Vec2::splat(size)), Sense::Click);
    ui.ctx.focusable(r.id);
    let name = if playing { "Pause" } else { "Play" };
    if let Some(n) = ui.access(r.id, rust_glass::accessibility::Role::Button, r.rect) {
        n.label(name);
    }
    if r.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    let grow = ui.ctx.animate(id.with("g"), if r.held { 0.94 } else if r.hovered { 1.06 } else { 1.0 }, Tuning::SNAP);
    let accent = ui.ctx.theme.accent;
    let ink = on_color(accent);
    let mut p = ui.painter();
    p.fill(r.rect.scale_from_center(grow, grow), Corner::Capsule, accent);
    let nudge = if playing { 0.0 } else { size * 0.02 };
    p.icon(center + vec2(nudge, 0.0), size * 0.46, if playing { Icon::Pause } else { Icon::Play }, ink);
    ui.focus_ring(r.id, r.rect, Corner::Capsule);
    r
}

/// Black or white, whichever can be read on `c`.
pub fn on_color(c: Color) -> Color {
    if c.luma() > 0.55 { Color::gray(0.06) } else { Color::WHITE }
}

pub fn clock(ms: u32) -> String {
    let s = ms / 1000;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn kind_icon(uri: &str) -> Icon {
    match split(uri).0 {
        "artist" => Icon::User,
        "liked" => Icon::Heart,
        "playlist" if uri.ends_with(":LL") => Icon::Heart,
        "playlist" => Icon::List,
        _ => Icon::Music,
    }
}

/// Whether the pointer is on `r`. During a press only where it began: what shows under the pointer
/// stays until the click is complete, and nothing lights up while something is dragged past.
pub fn over(ui: &Ui, r: Rect) -> bool {
    let i = &ui.ctx.input;
    i.pointer.is_some_and(|p| r.contains(p) && ui.clip.contains(p)) && (!ui.ctx.any_active() || r.contains(i.press_origin))
}

/// How long a song is, if that is known.
pub fn length(t: &Track) -> String {
    match (t.ms, Site::of(&t.uri)) {
        (0, Some(Site::YouTube)) => "Live".into(),
        (0, Some(_)) => String::new(),
        (ms, _) => clock(ms),
    }
}

/// What the user chose in a menu.
enum Act {
    Play,
    Mix,
    Queue,
    Heart(bool),
    Artist(Link),
    Album,
    Copy,
    Browser,
    AddTo(Card),
    Remove,
}

impl Tonearm {
    /// How round covers are, for the user's corner setting.
    pub fn corner(&self, size: f32) -> f32 {
        (self.settings.look.corners * (size / 220.0).sqrt()).min(size * 0.5)
    }

    pub fn cover(&mut self, ui: &mut Ui, r: Rect, cover: &Cover, corner: impl Into<Corner>, icon: Icon) {
        let corner = corner.into();
        if !r.intersects(&ui.clip) {
            return;
        }
        let px = (r.width() * ui.ctx.pixels_per_point) as u32;
        let image = pick(cover, px * 3 / 4).and_then(|a| Some((self.covers.get(a, ui.ctx.frame)?, a)));
        match image {
            Some((i, a)) => {
                let part = self.covers.middle(a, r.width() / r.height());
                ui.painter().image(r, corner, i, part, Color::WHITE);
            }
            None => {
                let (fill, c) = (ui.surface.fill_color(), ui.surface.tertiary_color());
                let mut p = ui.painter();
                p.fill(r, corner, fill);
                p.icon(r.center(), r.width() * 0.4, icon, c);
            }
        }
    }

    /// Is this list, or one of its songs, playing?
    fn is_context(&self, uri: &str) -> bool {
        self.current().playing() && !uri.is_empty() && self.current().context.uri == uri
    }

    /// Plays the list, or pauses it if it is what is playing.
    pub fn play_or_pause(&mut self, uri: &str) {
        if self.is_context(uri) { self.bar(Cmd::Pause) } else { self.play_uri(uri) }
    }

    pub fn is_playing_list(&self, uri: &str) -> bool {
        self.is_context(uri)
    }

    /// An album, artist or playlist with its cover, `width` wide.
    pub fn card(&mut self, ui: &mut Ui, r: Rect, card: &Card, id: Id) {
        if !r.intersects(&ui.clip) {
            return;
        }
        let resp = ui.interact(id, r, Sense::Click);
        ui.ctx.focusable(id);
        if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r) {
            n.label(card.name.as_str());
        }
        let pic = Rect::from_min_size(r.min + vec2(8.0, 8.0), Vec2::splat(r.width() - 16.0));
        let playable = !card.uri.starts_with("spotify:track:");
        let button = pic.max - Vec2::splat(26.0);
        let playing = self.is_context(&card.uri);
        let h = ui.ctx.animate_bool(id.with("h"), over(ui, r) || resp.held, Tuning::SNAP);
        let fill = ui.surface.fill_color().fade(h * 0.8);
        let corner = self.corner(r.width() + 40.0);
        ui.painter().fill(r, corner, fill);
        if card.round() {
            self.cover(ui, pic, &card.cover, Corner::Capsule, Icon::User);
        } else {
            let corner = self.corner(pic.width());
            self.cover(ui, pic, &card.cover, corner, kind_icon(&card.uri));
        }
        let (c, c2) = (ui.surface.text_color(), ui.surface.secondary_color());
        put(ui, pic.min.x, pic.max.y + 16.0, &card.name, semibold(13.0), c, pic.width());
        put(ui, pic.min.x, pic.max.y + 33.0, &card.sub, TextStyle::new(12.0), c2, pic.width());
        ui.focus_ring(id, r, corner);
        if playable && (h > 0.05 || playing) {
            let old = std::mem::replace(&mut ui.opacity, if playing { 1.0 } else { h });
            if play_at(ui, id.with("play"), button, 38.0, playing).clicked {
                self.play_or_pause(&card.uri);
            }
            ui.opacity = old;
        }
        if resp.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        if resp.clicked {
            self.open_uri(&card.uri);
        }
        self.card_menu(ui, &resp, card);
    }

    pub fn card_menu(&mut self, ui: &mut Ui, target: &Response, card: &Card) {
        let heart = if ui.ctx.popup_open(target.id.with("ctx")) { self.heart(&card.uri) } else { None };
        let mut act = None;
        context_menu(ui.ctx, target, 230.0, |ui| {
            let mut item = |ui: &mut Ui, icon, text: &str, a| {
                if ui.add(MenuItem::new(text).icon(icon)).clicked {
                    act = Some(a);
                }
            };
            item(ui, Icon::Play, "Play", Act::Play);
            match (card.round(), card.mine, heart) {
                (_, true, _) => {}
                (true, _, Some(on)) => item(ui, Icon::Heart, if on { "Unfollow" } else { "Follow" }, Act::Heart(!on)),
                (_, _, Some(on)) => item(ui, Icon::Heart, if on { "Remove from library" } else { "Save to library" }, Act::Heart(!on)),
                _ => {}
            }
            item(ui, Icon::Link, "Copy link", Act::Copy);
            item(ui, Icon::Share, &format!("Open on {}", Site::of(&card.uri).map_or("Spotify", Site::name)), Act::Browser);
        });
        let Some(act) = act else { return };
        ui.ctx.close_popups();
        match act {
            Act::Play => self.play_uri(&card.uri),
            Act::Heart(on) => self.set_heart(&card.uri, on),
            Act::Copy => ui.ctx.copy_text(page_address(&card.uri)),
            _ => ui.ctx.host_commands.push(HostCommand::OpenUrl(page_address(&card.uri))),
        }
    }

    /// A heart that saves or removes. Shows nothing until Spotify has answered.
    pub fn heart_at(&mut self, ui: &mut Ui, id: Id, center: Vec2, size: f32, uri: &str) -> bool {
        let Some(on) = self.heart(uri) else { return false };
        let name = match (Site::of(uri).is_some(), on) {
            (true, true) => "Remove from Liked Songs",
            (true, false) => "Save to Liked Songs",
            (false, true) => "Remove from library",
            (false, false) => "Save to library",
        };
        let r = icon_at(ui, id, center, size, Icon::Heart, name, on);
        if r.clicked {
            self.set_heart(uri, !on);
        }
        r.hovered
    }

    /// The artists of a song, each one a link.
    pub fn artist_links(&mut self, ui: &mut Ui, id: Id, x: f32, y: f32, artists: &[Link], style: TextStyle, width: f32) -> bool {
        let color = ui.surface.secondary_color();
        let mut used = 0.0;
        let mut hovered = false;
        for (i, a) in artists.iter().enumerate() {
            if i > 0 {
                used += put(ui, x + used, y, ", ", style, color, 20.0);
            }
            let left = width - used;
            if left < 24.0 {
                break;
            }
            let (r, w) = link(ui, id.with(("artist", i)), x + used, y, &a.name, style, color, left);
            used += w;
            hovered |= r.hovered;
            if r.clicked {
                self.open_uri(&a.uri);
            }
        }
        hovered
    }

    pub fn row_height(&self) -> f32 {
        (54.0 * self.settings.look.density.scale()).round()
    }

    /// The songs of the list `key`, from the current position down. Only visible rows are drawn, and
    /// the next part is read when its end comes near.
    pub fn songs(&mut self, ui: &mut Ui, key: &str, most: usize) {
        let shown = if key == "liked" { ALL } else { key };
        let Some(list) = self.lists.get(shown) else { return self.list_end(ui, key) };
        let (n, all) = (list.tracks.len().min(most), list.tracks.len());
        let mine = list.head.as_ref().filter(|h| h.mine).map(|h| h.uri.clone());
        let (h, w) = (self.row_height(), ui.available_width());
        let area = ui.allocate(vec2(w, n as f32 * h));
        let first = ((ui.clip.min.y - area.min.y) / h).floor().max(0.0) as usize;
        let last = (((ui.clip.max.y - area.min.y) / h).ceil().max(0.0) as usize).min(n);
        for i in first..last {
            let Some(t) = self.lists.get(shown).and_then(|l| l.tracks.get(i)).cloned() else { break };
            let r = rect(area.min.x, area.min.y + i as f32 * h, w, h);
            if self.song(ui, r, i, &t, mine.as_deref()) {
                match Site::of(key) {
                    Some(site) => self.play_song(site, key, i),
                    None => self.play_from(key, Some(&t.uri)),
                }
            }
        }
        if most > all && last + 20 > all {
            self.more(key);
        }
        self.list_end(ui, key);
    }

    /// Says what is up at the end of a list: loading, an error, or nothing there.
    pub fn list_end(&mut self, ui: &mut Ui, key: &str) {
        let Some(l) = self.lists.get(key) else { return };
        if let Some(e) = l.error.clone() {
            ui.secondary(&e);
            if ui.button("Try again").clicked {
                self.reload(key);
            }
        } else if l.loading && l.tracks.is_empty() && l.cards.is_empty() {
            ui.horizontal_centered(|ui| ui.add(Spinner::new().size(26.0)));
        }
    }

    /// One song. Returns `true` when it should be played.
    pub fn song(&mut self, ui: &mut Ui, r: Rect, index: usize, t: &Track, playlist: Option<&str>) -> bool {
        let id = ui.make_id(("song", index, &t.uri));
        let row = ui.interact(id, r, Sense::Click);
        if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r) {
            n.label(t.name.as_str());
        }
        let over = over(ui, r);
        let site = Site::of(&t.uri);
        let current = self.current().track.as_ref().is_some_and(|n| n.uri == t.uri);
        let accent = ui.ctx.theme.accent;
        let (c, c2, fill) = (ui.surface.text_color(), ui.surface.secondary_color(), ui.surface.fill_color());
        let corner = self.corner(80.0);
        if current {
            ui.painter().fill(r.shrink2(vec2(0.0, 1.0)), corner, accent.alpha(0.14));
        } else if over || row.held {
            ui.painter().fill(r.shrink2(vec2(0.0, 1.0)), corner, fill.fade(0.7));
        }
        let y = r.center().y;
        let size = r.height() - 14.0;
        let pic = Rect::from_min_size(vec2(r.min.x + 40.0, y - size * 0.5), Vec2::splat(size));
        let left = rect(r.min.x + 4.0, r.min.y, 34.0, r.height());

        // Number, or a play button while the pointer is there.
        let mut play = row.double_clicked;
        if over {
            let icon = if current && self.current().playing() { Icon::Pause } else { Icon::Play };
            if icon_at(ui, id.with("play"), left.center(), 15.0, icon, "Play", false).clicked {
                if current { self.bar(Cmd::Play(None)) } else { play = true }
            }
        } else if current {
            self.bars(ui, left.center());
        } else {
            let l = ui.layout_text(&(index + 1).to_string(), &TextStyle::new(12.0));
            ui.painter().text_centered(left, &l, c2, 1.0);
        }
        self.cover(ui, pic, &t.cover, self.corner(size), Icon::Music);

        let wide = r.width() > 620.0;
        let right = r.max.x - 128.0;
        let x = pic.max.x + 12.0;
        let middle = if wide { r.min.x + r.width() * 0.52 } else { right };
        let room = middle - x - 16.0;
        let title = if current { accent } else { c };
        let mut tx = x;
        put(ui, tx, y - 9.0, &t.name, TextStyle::new(14.0).weight(Weight::Medium), title, room);
        if t.explicit {
            let b = rect(tx, y + 3.0, 14.0, 14.0);
            let l = ui.layout_text("E", &TextStyle::new(9.0).weight(Weight::Bold));
            let mut p = ui.painter();
            p.fill(b, 3.0, fill);
            p.text_centered(b, &l, c2, 1.0);
            tx += 19.0;
        }
        self.artist_links(ui, id, tx, y + 10.0, &t.artists, TextStyle::new(12.5), room - (tx - x));
        if wide && !t.album.name.is_empty() {
            let (a, _) = link(ui, id.with("album"), middle, y, &t.album.name, TextStyle::new(12.5), c2, right - middle - 12.0);
            if a.clicked {
                self.open_uri(&t.album.uri);
            }
        }
        if let (true, Some(s)) = (wide, site) {
            put(ui, middle, y, s.name(), TextStyle::new(12.5), c2, right - middle - 12.0);
        }
        // An empty heart only where the pointer is, so the saved songs stand out.
        if self.heart(&t.uri) == Some(true) || over {
            self.heart_at(ui, id.with("heart"), vec2(right + 14.0, y), 16.0, &t.uri);
        }
        let l = ui.layout_text(&length(t), &TextStyle::new(12.5));
        ui.painter().text(vec2(right + 78.0 - l.size.x, y - l.size.y * 0.5), &l, c2);
        let mut target = row;
        if icon_at(ui, id.with("more"), vec2(r.max.x - 24.0, y), 16.0, Icon::Ellipsis, "More", false).clicked {
            target.secondary_clicked = true;
        }
        if let Some(Act::Play) = self.song_menu(ui, &target, t, playlist) {
            play = true;
        }
        play
    }

    /// Three little bars that move while the song plays.
    fn bars(&mut self, ui: &mut Ui, center: Vec2) {
        let on = self.current().playing() && !ui.ctx.theme.reduce_motion;
        let (time, accent) = (ui.ctx.time as f32, ui.ctx.theme.accent);
        for i in 0..3 {
            let h = if on { 5.0 + 4.5 * (1.0 + (time * (5.0 + i as f32 * 1.3) + i as f32 * 2.0).sin()) } else { 5.0 };
            let x = center.x + (i as f32 - 1.0) * 5.0;
            ui.painter().fill(rect(x - 1.5, center.y + 7.0 - h, 3.0, h), Corner::Capsule, accent);
        }
        if on {
            ui.ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    fn song_menu(&mut self, ui: &mut Ui, target: &Response, t: &Track, playlist: Option<&str>) -> Option<Act> {
        let menu = target.id.with("ctx");
        let open = ui.ctx.popup_open(menu) || target.secondary_clicked;
        let heart = if open { self.heart(&t.uri) } else { None };
        let mine: Vec<Card> = if open {
            self.lists.get("playlists").map(|l| l.cards.iter().filter(|c| c.mine).cloned().collect()).unwrap_or_default()
        } else {
            vec![]
        };
        // The same menu shows the playlists after "Add to playlist".
        let choosing = menu.with("playlists");
        if target.secondary_clicked {
            ui.ctx.set(choosing, false);
        }
        let mut choose: bool = ui.ctx.get(choosing);
        let (site, mixed) = (Site::of(&t.uri), self.mixed.is_some());
        let mut act = None;
        context_menu(ui.ctx, target, 250.0, |ui| {
            let mut item = |ui: &mut Ui, icon, text: &str, a| {
                if ui.add(MenuItem::new(text).icon(icon)).clicked {
                    act = Some(a);
                }
            };
            if choose {
                ui.caption("Add to");
                let rows = mine.len().clamp(1, 8) as f32;
                ScrollArea::new().id("playlists").height(rows * 38.0).show(ui, |ui| {
                    ui.spacing = 2.0;
                    if mine.is_empty() {
                        ui.secondary("You have no playlist of your own yet.");
                    }
                    for p in &mine {
                        item(ui, Icon::List, &p.name, Act::AddTo(p.clone()));
                    }
                });
                return;
            }
            item(ui, Icon::Play, "Play", Act::Play);
            // Spotify's own queue only takes its own songs.
            if site.is_none() || mixed {
                item(ui, Icon::Plus, "Add to queue", Act::Queue);
            }
            if site == Some(Site::YouTube) {
                item(ui, Icon::Sparkles, "Mix from this", Act::Mix);
            }
            if site.is_none() && ui.add(MenuItem::new("Add to playlist…").icon(Icon::List)).clicked {
                choose = true;
            }
            let mut item = |ui: &mut Ui, icon, text: &str, a| {
                if ui.add(MenuItem::new(text).icon(icon)).clicked {
                    act = Some(a);
                }
            };
            if let Some(on) = heart {
                item(ui, Icon::Heart, if on { "Remove from Liked Songs" } else { "Save to Liked Songs" }, Act::Heart(!on));
            }
            if playlist.is_some() {
                item(ui, Icon::Trash, "Remove from this playlist", Act::Remove);
            }
            ui.separator();
            if let Some(a) = t.artists.first().filter(|a| !a.uri.is_empty()) {
                item(ui, Icon::User, "Go to artist", Act::Artist(a.clone()));
            }
            if site.is_none() && !t.album.uri.is_empty() {
                item(ui, Icon::Music, "Go to album", Act::Album);
            }
            item(ui, Icon::Link, "Copy link", Act::Copy);
            item(ui, Icon::Share, &format!("Open on {}", site.map_or("Spotify", Site::name)), Act::Browser);
        });
        ui.ctx.set(choosing, choose);
        let act = act?;
        ui.ctx.close_popups();
        // SoundCloud's songs are played by number; their page is noted as the album.
        let page = page_address(if site == Some(Site::SoundCloud) { &t.album.uri } else { &t.uri });
        match act {
            Act::Play => return Some(Act::Play),
            Act::Mix => self.play_mix(&format!("{MIX}{}", split(&t.uri).1)),
            Act::Queue => {
                if mixed { self.queue_mixed(t.clone()) } else { self.send(Cmd::Queue(t.uri.clone())) }
                ui.ctx.toast(Some(Icon::Check), format!("{} comes next", t.name));
            }
            Act::Heart(on) => self.set_heart(&t.uri, on),
            Act::Artist(a) => self.open_uri(&a.uri),
            Act::Album => self.open_uri(&t.album.uri),
            Act::Copy => ui.ctx.copy_text(page),
            Act::Browser => ui.ctx.host_commands.push(HostCommand::OpenUrl(page)),
            Act::AddTo(playlist) => self.job(Job::AddTo { playlist, tracks: vec![t.uri.clone()] }),
            Act::Remove => self.job(Job::RemoveFrom { playlist: playlist?.into(), track: t.uri.clone() }),
        }
        None
    }

    /// A row of cards that scrolls sideways, with a title.
    pub fn shelf(&mut self, ui: &mut Ui, id: &'static str, title: &str, key: &str, cards: &[Card]) {
        let waiting = self.lists.get(key).is_none_or(|l| l.empty_yet());
        if cards.is_empty() && !waiting {
            return;
        }
        ui.space(6.0);
        ui.subheading(title);
        let w = self.settings.layout.covers;
        let h = w + 40.0;
        ScrollArea::horizontal().id(id).height(h).fade_sides(16.0, 16.0).show(ui, |ui| {
            ui.spacing = 4.0;
            if waiting {
                for _ in 0..8 {
                    let r = ui.allocate(vec2(w, h));
                    self.cover(ui, Rect::from_min_size(r.min + vec2(8.0, 8.0), Vec2::splat(w - 16.0)), &vec![], self.corner(w), Icon::Music);
                }
            }
            for (i, c) in cards.iter().enumerate() {
                let r = ui.allocate(vec2(w, h));
                let id = ui.make_id((i, &c.uri));
                self.card(ui, r, c, id);
            }
        });
    }

    /// All cards of a list as a grid that grows while scrolling.
    pub fn grid(&mut self, ui: &mut Ui, key: &str) {
        let Some(l) = self.lists.get(key) else { return };
        let words = self.filter.to_lowercase();
        let show = |c: &Card| words.is_empty() || c.name.to_lowercase().contains(&words) || c.sub.to_lowercase().contains(&words);
        let picked: Vec<usize> = l.cards.iter().enumerate().filter(|(_, c)| show(c)).map(|(i, _)| i).collect();
        let w = ui.available_width();
        let columns = (w / self.settings.layout.covers).floor().max(1.0);
        let cw = w / columns;
        let ch = cw + 44.0;
        let columns = columns as usize;
        let area = ui.allocate(vec2(w, picked.len().div_ceil(columns) as f32 * ch));
        for (slot, i) in picked.iter().enumerate() {
            let r = rect(area.min.x + (slot % columns) as f32 * cw, area.min.y + (slot / columns) as f32 * ch, cw - 4.0, ch - 4.0);
            if r.intersects(&ui.clip) {
                let c = self.lists[key].cards[*i].clone();
                let id = ui.make_id((key, &c.uri, *i));
                self.card(ui, r, &c, id);
            }
        }
        if area.max.y < ui.clip.max.y + 600.0 {
            self.more(key);
        }
        self.list_end(ui, key);
    }

    pub fn open_context(&mut self) {
        let uri = self.current().context.uri.clone();
        if uri == "liked" {
            self.open(Route::Liked);
        } else if let Some(site) = self.last {
            if uri.matches(':').count() > 1 { self.open_uri(&uri) } else { self.open(Route::Site(site)) }
        } else if ["album", "artist", "playlist"].contains(&split(&uri).0) {
            self.open_uri(&uri);
        } else if let Some(t) = &self.now.track {
            let uri = t.album.uri.clone();
            self.open_uri(&uri);
        } else {
            self.open(Route::Liked);
        }
    }
}

/// The albums of a list of songs, each once.
pub fn albums_of(tracks: &[Track]) -> Vec<Card> {
    let mut out: Vec<Card> = Vec::new();
    for t in tracks {
        if !t.album.uri.is_empty() && !out.iter().any(|c| c.uri == t.album.uri) {
            out.push(Card { uri: t.album.uri.clone(), name: t.album.name.clone(), sub: names(&t.artists), cover: t.cover.clone(), ..Card::default() });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn times() {
        assert_eq!([0, 61_999, 3_600_000].map(super::clock), ["0:00", "1:01", "1:00:00"]);
    }
}
