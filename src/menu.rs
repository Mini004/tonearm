//! The small window above the tray icon: what is playing, its buttons, and what else is wanted there.

use crate::app::{Route, Tonearm};
use crate::covers::{Covers, Pixels};
use crate::parts::{on_color, put, semibold};
use crate::settings::Look;
use crate::{deck, tray};
use crate::update::News;
use rust_glass::context::{Cursor, HostCommand};
use rust_glass::flyout::Flyout;
use rust_glass::input::Key;
use rust_glass::prelude::*;
use std::time::{Duration, Instant};

const WIDTH: f32 = 344.0;
const EDGE: f32 = 10.0;
/// Height of the upper panel, with the song.
const SONG: f32 = 196.0;
/// Height of the line about updates and of the buttons at the bottom.
const LINE: f32 = 36.0;
const FOOT: f32 = 38.0;
const ROWS: usize = 6;
pub const SLEEP: [(u64, &str); 4] = [(0, "Off"), (15, "15"), (30, "30"), (60, "60")];

/// What the second window needs of its own: pictures and look belong to one window.
pub struct Side {
    covers: Covers,
    look: Option<Look>,
}

#[derive(Default)]
pub struct Menu {
    pub open: bool,
    side: Option<Side>,
    /// Pictures that have arrived for it.
    pub arrived: Vec<(String, Option<Pixels>)>,
    closed: Option<Instant>,
    /// Counts the times it was opened, so each one moves in anew.
    turn: u32,
}

impl Tonearm {
    fn menu_row(&self) -> f32 {
        (34.0 * self.settings.look.density.scale()).round() + 2.0
    }

    pub fn menu_size(&self) -> (f32, f32) {
        (WIDTH, EDGE + SONG + EDGE + 16.0 + ROWS as f32 * self.menu_row() + LINE + EDGE + FOOT + EDGE)
    }

    pub fn tray_click(&mut self, ctx: &mut Context, click: tray::Click) {
        match click {
            tray::Click::Open => {
                ctx.host_commands.push(HostCommand::Flyout(None));
                ctx.show_window();
            }
            // The press on the icon has just closed it, and this is the release.
            tray::Click::Menu(..) if self.menu.closed.is_some_and(|c| c.elapsed() < Duration::from_millis(400)) => {}
            tray::Click::Menu(..) if self.menu.open => ctx.host_commands.push(HostCommand::Flyout(None)),
            tray::Click::Menu(x, y) => {
                self.menu.open = true;
                self.menu.turn += 1;
                ctx.host_commands.push(HostCommand::Flyout(Some(Flyout { size: self.menu_size(), at: (x, y), area: tray::work_area(x, y) })));
            }
        }
    }

    pub fn menu_closed(&mut self) {
        self.menu.open = false;
        self.menu.closed = Some(Instant::now());
    }

    /// Draws the whole window.
    pub fn draw_menu(&mut self, ctx: &mut Context) {
        let mut side = self.menu.side.take().unwrap_or_else(|| {
            self.add_fonts(ctx);
            Side { covers: Covers::new(self.dir.join("covers"), self.outbox(), true), look: None }
        });
        std::mem::swap(&mut self.covers, &mut side.covers);
        std::mem::swap(&mut self.look, &mut side.look);
        for (key, pixels) in std::mem::take(&mut self.menu.arrived) {
            self.covers.loaded(ctx, key, pixels);
        }
        self.apply_look(ctx);
        if ctx.input.take_key(Key::Escape) {
            ctx.host_commands.push(HostCommand::Flyout(None));
        }
        self.backdrop(ctx);
        // It moves up a little while it opens.
        let t = ctx.animate_bool(Id::new(("menu", self.menu.turn)), true, Tuning::SMOOTH);
        let down = if self.settings.look.calm { 0.0 } else { (1.0 - t.min(1.0)) * 18.0 };
        self.menu_panels(ctx, down);
        let line = if ctx.theme.dark { Color::WHITE } else { Color::BLACK }.alpha(0.16);
        let screen = ctx.screen;
        region(ctx, "menu-edge", screen, |ui| ui.painter().stroke(screen.expand(-0.5), 12.0, 1.0, line));
        std::mem::swap(&mut self.covers, &mut side.covers);
        std::mem::swap(&mut self.look, &mut side.look);
        self.menu.side = Some(side);
        self.finish(ctx);
    }

    fn menu_panels(&mut self, ctx: &mut Context, down: f32) {
        let corner = self.settings.look.corners.min(20.0);
        let w = ctx.screen.width() - 2.0 * EDGE;
        let song = rect(EDGE, EDGE + down, w, SONG);
        Panel::new("menu-song", song).corner(corner).padding(0.0).show(ctx, |ui| self.menu_song(ui, song));

        let rows = rect(EDGE, song.max.y + EDGE, w, 16.0 + ROWS as f32 * self.menu_row() + LINE);
        Panel::new("menu-rows", rows).corner(corner).padding(8.0).show(ctx, |ui| {
            ui.spacing = 2.0;
            self.menu_rows(ui);
            self.update_line(ui);
        });

        let foot = rect(EDGE, rows.max.y + EDGE, w, FOOT);
        region(ctx, "menu-foot", foot, |ui| {
            let each = (w - 2.0 * 8.0) / 3.0;
            for (i, (icon, name)) in [(Icon::Gear, "Settings"), (Icon::Redo, "Restart"), (Icon::Close, "Quit")].into_iter().enumerate() {
                let r = rect(foot.min.x + (each + 8.0) * i as f32, foot.min.y, each, FOOT);
                if !cell(ui, r, corner.min(FOOT * 0.5), Some(icon), name, false) {
                    continue;
                }
                match i {
                    0 => {
                        self.open(Route::Settings);
                        self.show_main(ui.ctx);
                    }
                    1 => self.restart(ui.ctx),
                    _ => self.quit(ui.ctx),
                }
            }
        });
    }

    fn show_main(&mut self, ctx: &mut Context) {
        ctx.host_commands.push(HostCommand::Flyout(None));
        ctx.show_window();
    }

    fn menu_song(&mut self, ui: &mut Ui, r: Rect) {
        let (c, c2) = (ui.surface.text_color(), ui.surface.secondary_color());
        let track = self.current().track.clone();
        let whole = rect(r.min.x + 12.0, r.min.y + 12.0, 60.0, 60.0);
        let pic = track.as_ref().map_or(whole, |t| deck::frame(whole, &t.uri));
        let cover = track.as_ref().map(|t| t.cover.clone()).unwrap_or_default();
        self.cover(ui, pic, &cover, self.corner(60.0), Icon::Music);
        let open = ui.interact(ui.make_id("cover"), pic, Sense::Click);
        if open.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        if open.clicked {
            self.open(Route::Playing);
            self.show_main(ui.ctx);
        }
        let (x, y) = (pic.max.x + 12.0, pic.center().y);
        let room = r.max.x - x - 44.0;
        match &track {
            Some(t) => {
                put(ui, x, y - 10.0, &t.name, semibold(15.0), c, room);
                put(ui, x, y + 11.0, &crate::model::names(&t.artists), TextStyle::new(13.0), c2, room);
                let id = ui.make_id("heart");
                self.heart_at(ui, id, vec2(r.max.x - 25.0, y), 17.0, &t.uri);
            }
            None => {
                put(ui, x, y - 10.0, "Nothing is playing", semibold(15.0), c, room);
                let hint = if self.ready() { "Press play for your Liked Songs" } else { "Open Tonearm to connect Spotify" };
                put(ui, x, y + 11.0, hint, TextStyle::new(12.5), c2, room);
            }
        }
        self.time_line(ui, rect(r.min.x + 50.0, r.min.y + 80.0, r.width() - 100.0, 32.0));
        for (i, what) in ["shuffle", "previous", "play", "next", "repeat"].into_iter().enumerate() {
            self.play_button(ui, what, vec2(r.center().x + 46.0 * (i as f32 - 2.0), r.min.y + 132.0));
        }
        let y = r.max.y - 22.0;
        self.mute_button(ui, vec2(r.min.x + 25.0, y));
        self.volume_slider(ui, rect(r.min.x + 46.0, y - 16.0, r.width() - 46.0 - 52.0, 32.0));
        self.dj_button(ui, vec2(r.max.x - 25.0, y));
    }

    fn menu_rows(&mut self, ui: &mut Ui) {
        if self.menu_entry(ui, Icon::Expand, "Open Tonearm") {
            self.show_main(ui.ctx);
        }
        if self.menu_entry(ui, Icon::Heart, "Play Liked Songs") {
            self.play_uri("liked");
        }

        let name = match self.sleep {
            Some(at) => format!("Stops in {} min", at.saturating_duration_since(Instant::now()).as_secs().div_ceil(60)),
            None => "Sleep timer".into(),
        };
        let r = self.side_row(ui, "sleep", &name, false, false, |_, ui, r, c| ui.painter().icon(r.center(), 17.0, Icon::Moon, c)).rect;
        let mut i = self.sleep_choice;
        let at = rect(r.max.x - 152.0, r.center().y - 13.0, 146.0, 26.0);
        if ui.in_rect("sleep-choice", at, |ui| ui.add(Segmented::new(&mut i, &SLEEP.map(|s| s.1)).width(at.width()).scale(0.8))).changed {
            self.set_sleep(i);
        }

        let mut on = self.settings.system.stay;
        if self.menu_switch(ui, Icon::Music, "Keep playing when closed", &mut on) {
            self.settings.system.stay = on;
        }
        let mut on = self.autostart;
        if self.menu_switch(ui, Icon::Desktop, "Start with Windows", &mut on) {
            self.set_autostart(on);
        }
        let mut on = self.settings.system.auto_update;
        if self.menu_switch(ui, Icon::Download, "Update by itself", &mut on) {
            self.settings.system.auto_update = on;
        }
    }

    fn menu_entry(&mut self, ui: &mut Ui, icon: Icon, name: &str) -> bool {
        self.side_row(ui, name, name, false, false, |_, ui, r, c| ui.painter().icon(r.center(), 17.0, icon, c)).clicked
    }

    /// The whole row flips the switch. Returns whether it did.
    fn menu_switch(&mut self, ui: &mut Ui, icon: Icon, name: &str, on: &mut bool) -> bool {
        let row = self.side_row(ui, name, name, false, false, |_, ui, r, c| ui.painter().icon(r.center(), 17.0, icon, c));
        let accent = ui.ctx.theme.accent;
        let at = Rect::from_center_size(vec2(row.rect.max.x - 30.0, row.rect.center().y), vec2(50.0, 24.0));
        let s = ui.in_rect(("switch", name), at, |ui| ui.add(Toggle::new(on).tint(accent).scale(0.8)));
        ui.ctx.access_label(s.id, name);
        if row.clicked && !s.clicked {
            *on = !*on;
        }
        s.changed || row.clicked
    }

    /// One line about updates with its button, also used on the settings page.
    pub fn update_line(&mut self, ui: &mut Ui) {
        let r = ui.allocate(vec2(ui.available_width(), LINE));
        let (text, button) = match &self.update {
            News::Current => (format!("Tonearm {} is up to date", env!("CARGO_PKG_VERSION")), "Check"),
            News::Checking => ("Looking for updates…".into(), ""),
            News::Player => ("A new Spotify player is ready".into(), "Install"),
            News::App => ("A new Tonearm is ready".into(), "Restart"),
            News::Failed(_) => ("Could not look for updates".into(), "Again"),
        };
        let ready = matches!(self.update, News::Player | News::App);
        let color = if ready { ui.surface.text_color() } else { ui.surface.secondary_color() };
        put(ui, r.min.x + 10.0, r.center().y, &text, TextStyle::new(12.5), color, r.width() - 100.0);
        if button.is_empty() {
            return;
        }
        let at = rect(r.max.x - 80.0, r.center().y - 13.0, 74.0, 26.0);
        if cell(ui, at, 13.0, None, button, ready) {
            match self.update {
                News::Player => self.use_new_player(),
                News::App => self.restart(ui.ctx),
                _ => self.look_for_updates(),
            }
        }
    }
}

/// A button filling `r`. In the accent color with `strong`.
fn cell(ui: &mut Ui, r: Rect, corner: f32, icon: Option<Icon>, name: &str, strong: bool) -> bool {
    let id = ui.make_id(("cell", name));
    let b = ui.interact(id, r, Sense::Click);
    ui.ctx.focusable(id);
    if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r) {
        n.label(name);
    }
    if b.hovered {
        ui.ctx.cursor = Cursor::Pointer;
    }
    let h = ui.ctx.animate(id.with("h"), if b.held { 1.0 } else if b.hovered { 0.7 } else { 0.0 }, Tuning::SNAP);
    let accent = ui.ctx.theme.accent;
    let (fill, color) = if strong {
        (accent.lerp(Color::WHITE, h * 0.15), on_color(accent))
    } else {
        (ui.surface.fill_color().lerp(ui.surface.strong_fill_color(), h), ui.surface.secondary_color().lerp(ui.surface.text_color(), 0.5 + h * 0.5))
    };
    let l = ui.layout_text(name, &TextStyle::new(12.5).weight(Weight::Medium));
    let wide = l.size.x + if icon.is_some() { 21.0 } else { 0.0 };
    let mut x = r.center().x - wide * 0.5;
    let mut p = ui.painter();
    p.fill(r, corner, fill);
    if let Some(i) = icon {
        p.icon(vec2(x + 7.0, r.center().y), 14.0, i, color);
        x += 21.0;
    }
    p.text(vec2(x, r.center().y - l.size.y * 0.5), &l, color);
    ui.focus_ring(id, r, corner);
    b.clicked
}
