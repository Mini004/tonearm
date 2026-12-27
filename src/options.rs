//! The settings page and the steps to connect Spotify.

use crate::api::{Job, REDIRECT};
use crate::app::{Route, Tonearm};
use crate::pages::sidebar_entry;
use crate::parts::{entered, on_color, put, semibold};
use crate::player::{Cmd, Phase, good_key};
use crate::settings::{self, Backdrop, Density, Hex, LOUDNESS, Look, SIDEBAR, Slot};
use rust_glass::context::Cursor;
use rust_glass::prelude::*;

const FONTS: [&str; 14] = [
    "", "Segoe UI", "Segoe UI Variable Display", "Bahnschrift", "Calibri", "Candara", "Cascadia Mono", "Century Gothic", "Comic Sans MS", "Consolas", "Corbel",
    "Georgia", "Trebuchet MS", "Verdana",
];

fn row_color(ui: &mut Ui, title: &str, hex: &mut Hex) {
    SettingsRow::new(title).show(ui, |ui| {
        let mut c = Color::hex(hex.0);
        if ui.color_picker(&mut c).changed {
            *hex = Hex(c.to_hex() >> 8);
        }
    });
}

fn row_slider(ui: &mut Ui, title: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, step: f32) {
    SettingsRow::new(title).show(ui, |ui| {
        ui.add(Slider::new(value, range).step(step).width(220.0));
    });
}

fn row_toggle(ui: &mut Ui, title: &str, on: &mut bool) -> bool {
    let mut changed = false;
    let accent = ui.ctx.theme.accent;
    SettingsRow::new(title).show(ui, |ui| changed = ui.add(Toggle::new(on).tint(accent)).changed);
    changed
}

/// A title with a few choices. Returns `true` when another one was picked.
fn row_choice(ui: &mut Ui, title: &str, i: &mut usize, names: &[&str], width: f32) -> bool {
    let r = ui.allocate(vec2(ui.available_width(), 40.0));
    let c = ui.surface.text_color();
    let size = ui.ctx.theme.body_size;
    put(ui, r.min.x, r.center().y, title, TextStyle::new(size), c, r.width() - width - 10.0);
    let at = rect(r.max.x - width, r.min.y + 3.0, width, 34.0);
    ui.in_rect(title, at, |ui| ui.add(Segmented::new(i, names).width(width))).changed
}

fn slot_name(id: &str) -> (Icon, &'static str) {
    match id {
        "shuffle" => (Icon::Shuffle, "Shuffle"),
        "previous" => (Icon::SkipBack, "Previous"),
        "play" => (Icon::Play, "Play"),
        "next" => (Icon::SkipForward, "Next"),
        "repeat" => (Icon::Repeat, "Repeat"),
        "quality" => (Icon::Info, "Sound quality"),
        "volume" => (Icon::Volume, "Volume"),
        "dj" => (Icon::Mic, "DJ"),
        "lyrics" => (Icon::Lyrics, "Lyrics"),
        "expand" => (Icon::ChevronUp, "Large view"),
        "queue" => (Icon::List, "Queue"),
        other => sidebar_entry(other),
    }
}

/// A list whose entries can be dragged into another order and switched off.
fn slots(ui: &mut Ui, id: &'static str, title: &str, list: &mut Vec<Slot>) {
    ui.space(4.0);
    ui.secondary(title);
    let mut flip = None;
    let old = std::mem::replace(&mut ui.spacing, 2.0);
    let (_, rows) = ui.reorder_with_responses(id, list, |ui, s| {
        let w = ui.available_width();
        let r = ui.allocate(vec2(w, 34.0));
        let (icon, name) = slot_name(&s.id);
        let (c, c2) = (ui.surface.text_color(), ui.surface.tertiary_color());
        let color = if s.show { c } else { c2 };
        let y = r.center().y;
        let mut p = ui.painter();
        for i in 0..3 {
            p.line(vec2(r.min.x + 6.0, y - 4.0 + 4.0 * i as f32), vec2(r.min.x + 18.0, y - 4.0 + 4.0 * i as f32), 1.4, c2);
        }
        p.icon(vec2(r.min.x + 40.0, y), 16.0, icon, color);
        put(ui, r.min.x + 60.0, y, name, TextStyle::new(14.0), color, w - 140.0);
        if s.id != "play" {
            let mut on = s.show;
            let at = rect(r.max.x - 64.0, r.min.y + 2.0, 60.0, 31.0);
            let accent = ui.ctx.theme.accent;
            let t = ui.in_rect(("show", &s.id), at, |ui| ui.add(Toggle::new(&mut on).scale(0.85).tint(accent)));
            ui.ctx.access_label(t.id, name);
            if t.changed {
                flip = Some(s.id.clone());
            }
        }
    });
    ui.spacing = old;
    // A row takes the press for dragging, so the switches get a place of their own above it.
    for (row, s) in rows.iter().zip(list.iter()) {
        let at = Rect { min: vec2(row.rect.max.x - 64.0, row.rect.min.y), max: row.rect.max };
        if s.id == "play" {
            continue;
        }
        let r = ui.interact(ui.make_id((id, "switch", &s.id)), at, Sense::Click);
        if r.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        if r.clicked {
            flip = Some(s.id.clone());
        }
    }
    if let Some(s) = flip.and_then(|id| list.iter_mut().find(|s| s.id == id)) {
        s.show = !s.show;
    }
}

impl Tonearm {
    pub fn settings_page(&mut self, ui: &mut Ui) {
        ui.heading("Settings");
        let w = ui.available_width();
        ui.vertical(w, |ui| {
            ui.spacing = 10.0;
            self.look_section(ui);
            self.layout_section(ui);
            self.playback_section(ui);
            self.system_section(ui);
            self.account_section(ui);
        });
    }

    fn look_section(&mut self, ui: &mut Ui) {
        section(ui, "Look", |ui| {
            // Themes: the built-in ones, then the user's files.
            let folder = self.dir.join("themes");
            let mut themes = settings::built_in();
            if let Ok(files) = std::fs::read_dir(&folder) {
                themes.extend(files.flatten().filter_map(|f| settings::read_look(&f.path()).ok()));
            }
            let (cw, ch) = (92.0, 74.0);
            let columns = (ui.available_width() / cw).floor().max(1.0) as usize;
            let area = ui.allocate(vec2(ui.available_width(), themes.len().div_ceil(columns) as f32 * ch));
            let mut pick = None;
            for (i, t) in themes.iter().enumerate() {
                let r = rect(area.min.x + (i % columns) as f32 * cw, area.min.y + (i / columns) as f32 * ch, cw - 10.0, ch - 24.0);
                let id = ui.make_id(("theme", i));
                let b = ui.interact(id, r, Sense::Click);
                ui.ctx.focusable(id);
                if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r) {
                    n.label(format!("Theme {}", t.name));
                }
                if b.hovered {
                    ui.ctx.cursor = Cursor::Pointer;
                }
                let on = Look { name: t.name.clone(), ..self.settings.look.clone() } == *t;
                let c = ui.surface.text_color();
                let mut p = ui.painter();
                p.gradient(r, 12.0, Color::hex(t.background.0), Color::hex(t.background_2.0), vec2(0.4, 1.0));
                p.fill(Rect::from_center_size(r.center(), Vec2::splat(18.0)), Corner::Capsule, Color::hex(t.accent.0));
                p.stroke(r, 12.0, if on { 2.0 } else { 1.0 }, if on { c } else { c.fade(if b.hovered { 0.5 } else { 0.18 }) });
                put(ui, r.min.x + 2.0, r.max.y + 11.0, &t.name, TextStyle::new(11.5), c, cw - 12.0);
                ui.focus_ring(id, r, 12.0);
                if b.clicked {
                    pick = Some(t.clone());
                }
            }
            let l = &mut self.settings.look;
            if let Some(t) = pick {
                *l = t;
            }
            row_toggle(ui, "Dark", &mut l.dark);
            row_color(ui, "Accent color", &mut l.accent);
            row_color(ui, "Background, top", &mut l.background);
            row_color(ui, "Background, bottom", &mut l.background_2);
            let all = [Backdrop::Colors, Backdrop::Cover, Backdrop::Picture];
            let mut i = all.iter().position(|b| *b == l.backdrop).unwrap_or(0);
            if row_choice(ui, "Behind everything", &mut i, &["Colors", "Song cover", "My picture"], 310.0) {
                l.backdrop = all[i];
            }
            if l.backdrop == Backdrop::Picture {
                let e = ui.add(TextEdit::new(&mut l.picture).hint(r"Drop a picture on the window, or type its path: C:\Pictures\sea.jpg").width(ui.available_width()));
                self.typing |= e.focused;
            }
            if l.backdrop != Backdrop::Colors {
                row_slider(ui, "Blur", &mut l.backdrop_blur, 0.0..=1.0, 0.1);
                row_slider(ui, "Color over it", &mut l.backdrop_dim, 0.0..=1.0, 0.01);
            }
            row_slider(ui, "Solid panels", &mut l.panels, 0.0..=1.0, 0.01);
            row_slider(ui, "Round corners", &mut l.corners, 0.0..=30.0, 1.0);
            // Changing the size while dragging would move the slider away from the pointer.
            SettingsRow::new("Size of everything").show(ui, |ui| {
                let mut i = ((l.size - 0.8) / 0.1).round().clamp(0.0, 6.0) as usize;
                if ComboBox::new(&mut i, &["80 %", "90 %", "100 %", "110 %", "120 %", "130 %", "140 %"]).width(110.0).show(ui) {
                    l.size = 0.8 + 0.1 * i as f32;
                }
            });
            let all = [Density::Compact, Density::Normal, Density::Roomy];
            let mut i = all.iter().position(|d| *d == l.density).unwrap_or(1);
            if row_choice(ui, "Rows", &mut i, &["Compact", "Normal", "Roomy"], 270.0) {
                l.density = all[i];
            }
            SettingsRow::new("Font").show(ui, |ui| {
                let own = l.font.clone();
                let mut names: Vec<&str> = FONTS.iter().map(|f| if f.is_empty() { "Standard" } else { f }).collect();
                let mut i = FONTS.iter().position(|f| *f == own).unwrap_or(names.len());
                if i == names.len() {
                    names.push(&own);
                }
                if ComboBox::new(&mut i, &names).width(220.0).max_height(300.0).show(ui) && i < FONTS.len() {
                    l.font = FONTS[i].into();
                }
            });
            row_toggle(ui, "Calm animations", &mut l.calm);
            ui.separator();
            ui.horizontal(|ui| {
                let e = ui.add(TextEdit::new(&mut self.theme_name).hint("Name of your theme").width(220.0));
                self.typing |= e.focused;
                let good = !self.theme_name.trim().is_empty();
                ui.add_enabled(good, |ui| {
                    if ui.button("Save theme").clicked {
                        self.settings.look.name = self.theme_name.trim().into();
                        match settings::write_look(&folder, &self.settings.look) {
                            Ok(f) => ui.ctx.toast(Some(Icon::Check), format!("Saved as themes\\{f}")),
                            Err(e) => ui.ctx.toast(Some(Icon::Warning), format!("Not saved: {e}")),
                        }
                        self.theme_name.clear();
                    }
                });
                if ui.button("Themes folder").clicked {
                    let _ = std::fs::create_dir_all(&folder);
                    open_folder(&folder);
                }
            });
            ui.caption("A theme is one small file. Put a friend's file in the folder and it shows up here, or drop it on the window.");
        });
    }

    fn layout_section(&mut self, ui: &mut Ui) {
        section(ui, "Layout", |ui| {
            let l = &mut self.settings.layout;
            for (title, on, names) in [("Sidebar", &mut l.sidebar_right, ["Left", "Right"]), ("Player", &mut l.player_top, ["Bottom", "Top"])] {
                let mut i = *on as usize;
                if row_choice(ui, title, &mut i, &names, 180.0) {
                    *on = i == 1;
                }
            }
            row_toggle(ui, "My playlists, artists and albums in the sidebar", &mut l.sidebar_saved);
            row_slider(ui, "Size of covers", &mut l.covers, 100.0..=260.0, 5.0);
            SettingsRow::new("Page at the start").show(ui, |ui| {
                let names = SIDEBAR.map(|s| sidebar_entry(s).1);
                let mut i = SIDEBAR.iter().position(|s| *s == l.start).unwrap_or(0);
                if ComboBox::new(&mut i, &names).width(180.0).show(ui) {
                    l.start = SIDEBAR[i].into();
                }
            });
            ui.caption("Drag to change the order, switch off what you do not need. The sidebar's width changes by dragging its edge.");
            slots(ui, "slots-sidebar", "Sidebar", &mut l.sidebar);
            slots(ui, "slots-center", "Player, middle", &mut l.player_center);
            slots(ui, "slots-right", "Player, right", &mut l.player_right);
            ui.space(4.0);
            ui.horizontal(|ui| {
                if ui.button("Standard layout").clicked {
                    self.settings.layout = settings::Layout::default();
                }
            });
        });
    }

    fn playback_section(&mut self, ui: &mut Ui) {
        section(ui, "Playback", |ui| {
            let mut restart = false;
            let p = &mut self.settings.playback;
            let mut i = LOUDNESS.iter().position(|l| *l == p.loudness).unwrap_or(2);
            if row_choice(ui, "Same loudness for every song", &mut i, &["Off", "Quiet", "Normal", "Loud"], 310.0) {
                p.loudness = LOUDNESS[i].into();
                restart = true;
            }
            restart |= row_toggle(ui, "Use the sound card alone (no other sounds meanwhile)", &mut p.exclusive);
            if row_toggle(ui, "Media keys of the keyboard", &mut p.media_keys) {
                crate::keys::set(p.media_keys);
            }
            SettingsRow::new("Name in Spotify's device list").show(ui, |ui| {
                let e = ui.add(TextEdit::new(&mut p.device).width(200.0));
                self.typing |= e.focused;
                restart |= entered(ui, &e);
            });
            ui.caption("A new name counts after Enter. The player starts again when one of these changes, so the music stops for a moment.");
            if restart {
                self.restart_player();
            }
            self.player_state(ui);
        });
    }

    fn system_section(&mut self, ui: &mut Ui) {
        section(ui, "Tray and updates", |ui| {
            row_toggle(ui, "Keep playing when the window is closed", &mut self.settings.system.stay);
            let mut on = self.autostart;
            if row_toggle(ui, "Start with Windows, in the tray", &mut on) {
                self.set_autostart(on);
            }
            row_toggle(ui, "Update by itself", &mut self.settings.system.auto_update);
            self.update_line(ui);
            ui.caption("The icon beside the clock opens a small player with these switches, Restart and Quit. Updates are put in while no music plays.");
        });
    }

    fn account_section(&mut self, ui: &mut Ui) {
        section(ui, "Account", |ui| {
            if let Some(me) = self.me.clone() {
                ui.label(&format!("Logged in as {}", me.name));
            }
            ui.horizontal(|ui| {
                if ui.button("Connect Spotify…").clicked {
                    self.open(Route::Setup);
                }
                if self.logged_in && ui.button("Log out").clicked {
                    self.job(Job::Logout);
                }
                if ui.button("Settings folder").clicked {
                    open_folder(&self.dir);
                }
            });
            ui.caption("Everything is kept in that folder. settings.toml can be edited by hand while Tonearm runs. The login is encrypted by Windows.");
            ui.space(4.0);
            ui.caption(&format!("Tonearm {}. Not made or supported by Spotify. Sound comes from Spotify Soloist.", env!("CARGO_PKG_VERSION")));
        });
    }

    /// One line about the player, with a button if the user can do something about it.
    fn player_state(&mut self, ui: &mut Ui) {
        let text = match &self.phase {
            Phase::Missing => "The player is not installed.".into(),
            Phase::Installing(p) => format!("Installing the player, {:.0} %", p * 100.0),
            Phase::NeedsKey(_) => "The player needs your Soloist key.".into(),
            Phase::Starting => "The player is starting.".into(),
            Phase::Running if !self.now.paired => "The player waits for you to pick it in the Spotify app.".into(),
            Phase::Running => "The player is ready.".into(),
            Phase::Expired => "This version of the player is too old for Spotify.".into(),
            Phase::Failed(e) => e.clone(),
        };
        ui.horizontal(|ui| {
            ui.label(&text);
            if self.phase == Phase::Expired && ui.button("Update").clicked {
                self.send(Cmd::Install);
            }
            if matches!(self.phase, Phase::Failed(_)) && ui.button("Start again").clicked {
                self.restart_player();
            }
        });
    }

    /// The steps from nothing to music.
    pub fn setup_page(&mut self, ui: &mut Ui) {
        ScrollArea::new().fade(6.0, 18.0).insets(4.0, 24.0).content_width(620.0).show(ui, |ui| {
            ui.spacing = 10.0;
            ui.heading("Connect Spotify");
            ui.secondary("Tonearm uses Spotify's official ways in, which need Spotify Premium. You do this once.");
            let accounts = self.logged_in;
            step(ui, 1, "Log in", accounts, |ui| {
                ui.label("Spotify wants everyone to register their own copy of an app. It is free and takes two minutes:");
                ui.horizontal(|ui| {
                    ui.label("1.  Open");
                    ui.hyperlink("your Spotify dashboard", "https://developer.spotify.com/dashboard");
                    ui.label("and press “Create app”. Any name will do.");
                });
                ui.label("2.  Under “Redirect URIs” enter this address, then tick “Web API” and save:");
                ui.horizontal(|ui| {
                    ui.add(TextEdit::new(&mut REDIRECT.to_owned()).width(290.0));
                    if ui.button("Copy").clicked {
                        ui.ctx.copy_text(REDIRECT);
                        ui.ctx.toast(Some(Icon::Check), "Copied");
                    }
                });
                ui.label("3.  Copy the app's Client ID into this field. It is not secret; the “Client secret” is not needed.");
                ui.horizontal(|ui| {
                    let e = ui.add(TextEdit::new(&mut self.setup.client_id).hint("Client ID").width(330.0));
                    self.typing |= e.focused;
                    let id = self.setup.client_id.trim();
                    let good = id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()) || self.demo;
                    ui.add_enabled(good, |ui| {
                        if ui.prominent_button(if self.setup.waiting { "Open the browser again" } else { "Log in" }).clicked {
                            self.login();
                        }
                    });
                });
                if self.setup.waiting {
                    ui.secondary("Now allow the access in your browser.");
                }
            });

            let installed = !matches!(self.phase, Phase::Missing | Phase::Installing(_));
            step(ui, 2, "Get the player", installed && self.phase != Phase::Expired, |ui| {
                ui.label("The sound comes from Spotify Soloist, Spotify's own player without a window. Tonearm downloads it from Spotify.");
                ui.horizontal(|ui| {
                    ui.hyperlink("About Soloist", "https://developer.spotify.com/personal/documentation/soloist");
                    ui.hyperlink("Spotify's terms of use", "https://www.spotify.com/legal/end-user-agreement/");
                    ui.hyperlink("Developer terms", "https://developer.spotify.com/personal/documentation/terms");
                });
                ui.checkbox(&mut self.setup.agreed, "I have read Spotify's terms and accept them");
                if let Phase::Installing(p) = self.phase {
                    ui.progress(p);
                } else {
                    ui.horizontal(|ui| {
                        ui.add_enabled(self.setup.agreed, |ui| {
                            if ui.prominent_button(if self.phase == Phase::Expired { "Update the player" } else { "Download the player" }).clicked {
                                self.send(Cmd::Install);
                            }
                        });
                    });
                }
            });

            let keyed = matches!(self.phase, Phase::Running | Phase::Starting | Phase::Failed(_) | Phase::Expired);
            step(ui, 3, "Give the player your key", keyed, |ui| {
                ui.horizontal(|ui| {
                    ui.label("Generate a key on");
                    ui.hyperlink("Spotify's Soloist page", "https://developer.spotify.com/dashboard/soloist");
                    ui.label("and paste it here.");
                });
                ui.caption("Treat it like a password. It goes straight to the player and is not shown again.");
                if let Phase::NeedsKey(reason) = &self.phase && !reason.is_empty() {
                    ui.secondary(reason);
                }
                ui.horizontal(|ui| {
                    let e = ui.add(TextEdit::new(&mut self.setup.key).hint("Soloist key").password().width(330.0));
                    self.typing |= e.focused;
                    let good = good_key(self.setup.key.trim()) && matches!(self.phase, Phase::NeedsKey(_));
                    ui.add_enabled(good, |ui| {
                        if ui.prominent_button("Save key").clicked {
                            let key = std::mem::take(&mut self.setup.key);
                            self.send(Cmd::Key(key.trim().into()));
                        }
                    });
                });
            });

            step(ui, 4, "Pick the player on your phone", self.now.paired, |ui| {
                ui.label(&format!(
                    "Open the Spotify app on your phone, in the same Wi-Fi as this PC. Play something, tap the devices icon and choose “{}”. The Spotify app on this PC works too.",
                    self.settings.playback.device
                ));
                self.player_state(ui);
            });
            if self.logged_in {
                ui.horizontal(|ui| {
                    if ui.button(if self.ready() { "Done" } else { "Look around first" }).clicked {
                        self.open(Route::Home);
                    }
                });
            }
        });
    }

    /// Something was dropped on the window: a picture for the background or a theme.
    pub fn dropped(&mut self, ctx: &mut Context, path: &std::path::Path) {
        let kind = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
        if ["jpg", "jpeg", "png", "webp"].contains(&kind.as_str()) {
            self.settings.look.backdrop = Backdrop::Picture;
            self.settings.look.picture = path.to_string_lossy().into_owned();
        } else if kind == "toml" {
            match settings::read_look(path).and_then(|l| settings::write_look(&self.dir.join("themes"), &l).map(|_| l).map_err(|e| e.to_string())) {
                Ok(l) => {
                    ctx.toast(Some(Icon::Check), format!("Theme \"{}\" added", l.name));
                    self.settings.look = l;
                }
                Err(e) => ctx.toast(Some(Icon::Warning), format!("This is not a theme: {e}")),
            }
        } else {
            ctx.toast(Some(Icon::Info), "Drop a picture for the background, or a theme file");
        }
    }
}

/// A numbered card that folds away once it is done.
fn step(ui: &mut Ui, n: usize, title: &str, done: bool, f: impl FnOnce(&mut Ui)) {
    ui.card(|ui| {
        ui.spacing = 8.0;
        let r = ui.allocate(vec2(ui.available_width(), 28.0));
        let (accent, fill, c) = (ui.ctx.theme.accent, ui.surface.strong_fill_color(), ui.surface.text_color());
        let dot = Rect::from_center_size(vec2(r.min.x + 14.0, r.center().y), Vec2::splat(26.0));
        let l = ui.layout_text(&n.to_string(), &semibold(13.0));
        let mut p = ui.painter();
        p.fill(dot, Corner::Capsule, if done { accent } else { fill });
        if done {
            p.icon(dot.center(), 15.0, Icon::Check, on_color(accent));
        } else {
            p.text_centered(dot, &l, c, 1.0);
        }
        put(ui, r.min.x + 38.0, r.center().y, title, semibold(16.0), c, r.width() - 40.0);
        if !done {
            f(ui);
        }
    });
}

fn open_folder(path: &std::path::Path) {
    let _ = std::process::Command::new("explorer.exe").arg(path).spawn();
}
