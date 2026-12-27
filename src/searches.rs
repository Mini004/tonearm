//! Searching everywhere at once, and the last searches with a few songs each, in `data\searches.json`.

use crate::app::{Route, Tonearm};
use crate::deck::Site;
use crate::model::{Track, split};
use crate::parts::{icon_at, over, put, semibold};
use crate::tube::FIND;
use rust_glass::context::Cursor;
use rust_glass::prelude::*;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::{Duration, SystemTime};

const FILE: &str = "searches.json";
/// So many are kept.
const MOST: usize = 12;
/// YouTube does not allow keeping its names and pictures for longer.
const DAYS: u64 = 30;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Search {
    pub words: String,
    /// In seconds since 1970.
    pub at: u64,
    pub songs: Vec<Track>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Newest first. What cannot be read is gone, which is no loss here.
pub fn load(dir: &Path) -> Vec<Search> {
    let mut all: Vec<Search> = std::fs::read(dir.join(FILE)).ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default();
    all.retain(|s| s.at + DAYS * 86_400 > now());
    all
}

/// Puts these words first. A search that was only a step on the way to them makes room.
fn remember(all: &mut Vec<Search>, words: &str, now: u64) {
    let low = words.to_lowercase();
    let step = |s: &Search| s.at + 60 > now && low.starts_with(&s.words.to_lowercase());
    if all.first().is_some_and(step) {
        all.remove(0);
    }
    let old = all.iter().position(|s| s.words.to_lowercase() == low).map(|i| all.remove(i));
    all.insert(0, Search { words: words.into(), at: now, songs: old.map(|s| s.songs).unwrap_or_default() });
    all.truncate(MOST);
}

/// The lists a search is read into: Spotify's, YouTube's and SoundCloud's.
pub fn lists(words: &str) -> [String; 3] {
    [format!("find:{words}"), format!("{FIND}{words}"), format!("soundcloud:find:{words}")]
}

impl Tonearm {
    fn keep_searches(&self) {
        let part = self.dir.join(format!("{FILE}.part"));
        // Not worth a message when it fails.
        if let Ok(text) = serde_json::to_vec(&self.searches) {
            let _ = std::fs::write(&part, text).and_then(|()| std::fs::rename(part, self.dir.join(FILE)));
        }
    }

    /// The words stand for a moment now, or Enter was pressed: YouTube and SoundCloud search too.
    /// YouTube has only 100 searches a day, so it does not get every letter.
    pub fn search_sites(&mut self) {
        let words = self.words.clone();
        if words.is_empty() || self.route != Route::Search {
            return;
        }
        let [_, tube, cloud] = lists(&words);
        if self.tube.usable() {
            self.want(&tube);
        }
        self.want(&cloud);
        remember(&mut self.searches, &words, now());
        self.note_songs();
    }

    /// The newest search gets the first two songs of each list that is there by now.
    pub fn note_songs(&mut self) {
        let Some(s) = self.searches.first() else { return };
        let found = lists(&s.words).map(|k| self.lists.get(&k).map(|l| l.tracks.iter().take(2).cloned().collect::<Vec<_>>()).unwrap_or_default());
        let songs = found.concat();
        if !songs.is_empty() {
            self.searches[0].songs = songs;
        }
        self.keep_searches();
    }

    /// Whether this is a list of the newest search.
    pub fn of_search(&self, key: &str) -> bool {
        self.searches.first().is_some_and(|s| lists(&s.words).iter().any(|k| k == key))
    }

    pub fn search_again(&mut self, words: String) {
        self.query = words;
        self.search(true);
    }

    pub fn recent_searches(&mut self, ui: &mut Ui) {
        if self.searches.is_empty() {
            return;
        }
        ui.space(4.0);
        ui.subheading("Recent searches");
        let w = ui.available_width();
        let columns = (w / 260.0).floor().clamp(1.0, 3.0) as usize;
        let cw = (w - 8.0 * (columns - 1) as f32) / columns as f32;
        let (mut again, mut gone, mut play) = (None, None, None);
        for (n, s) in self.searches.clone().into_iter().enumerate() {
            let rows = s.songs.len().div_ceil(columns);
            let area = ui.allocate(vec2(w, 36.0 + rows as f32 * 60.0));
            if !area.intersects(&ui.clip) {
                continue;
            }
            let line = rect(area.min.x, area.min.y, w, 34.0);
            let id = ui.make_id(("search", &s.words));
            let b = ui.interact(id, Rect { min: line.min, max: vec2(line.max.x - 40.0, line.max.y) }, Sense::Click);
            ui.ctx.focusable(id);
            if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, line) {
                n.label(format!("Search for {}", s.words));
            }
            let (c, c2) = (ui.surface.text_color(), ui.surface.secondary_color());
            ui.painter().icon(vec2(line.min.x + 10.0, line.center().y), 14.0, Icon::Search, c2);
            put(ui, line.min.x + 28.0, line.center().y, &s.words, semibold(15.0), if b.hovered { ui.ctx.theme.accent } else { c }, w - 80.0);
            ui.focus_ring(id, line, 8.0);
            if b.hovered {
                ui.ctx.cursor = Cursor::Pointer;
            }
            if b.clicked {
                again = Some(s.words.clone());
            }
            if icon_at(ui, id.with("gone"), vec2(line.max.x - 16.0, line.center().y), 14.0, Icon::Close, "Forget this search", false).clicked {
                gone = Some(n);
            }
            for (i, t) in s.songs.iter().enumerate() {
                let r = rect(area.min.x + (i % columns) as f32 * (cw + 8.0), area.min.y + 36.0 + (i / columns) as f32 * 60.0, cw, 52.0);
                if self.small_song(ui, r, id.with(i), t) {
                    play = Some(t.clone());
                }
            }
        }
        if let Some(words) = again {
            self.search_again(words);
        }
        if let Some(n) = gone {
            self.searches.remove(n);
            self.keep_searches();
        }
        if let Some(t) = play {
            self.play_alone(&t);
        }
    }

    /// A song as a tile. Returns `true` when it should be played.
    fn small_song(&mut self, ui: &mut Ui, r: Rect, id: Id, t: &Track) -> bool {
        let b = ui.interact(id, r, Sense::Click);
        ui.ctx.focusable(id);
        if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, r) {
            n.label(t.name.as_str());
        }
        let h = ui.ctx.animate_bool(id.with("h"), over(ui, r), Tuning::SNAP);
        let (fill, c, c2) = (ui.surface.fill_color().fade(0.6 + 0.5 * h), ui.surface.text_color(), ui.surface.secondary_color());
        let corner = self.corner(100.0);
        ui.painter().fill(r, corner, fill);
        let pic = Rect::from_min_size(r.min, Vec2::splat(r.height()));
        self.cover(ui, pic, &t.cover, corner, Icon::Music);
        let current = self.current().track.as_ref().is_some_and(|n| n.uri == t.uri);
        let (x, room) = (pic.max.x + 12.0, r.max.x - pic.max.x - 24.0);
        put(ui, x, r.center().y - 9.0, &t.name, semibold(13.0), if current { ui.ctx.theme.accent } else { c }, room);
        let from = Site::of(&t.uri).map_or("Spotify", Site::name);
        put(ui, x, r.center().y + 10.0, &format!("{from} · {}", crate::model::names(&t.artists)), TextStyle::new(12.0), c2, room);
        ui.focus_ring(id, r, corner);
        if b.hovered {
            ui.ctx.cursor = Cursor::Pointer;
        }
        b.clicked
    }

    /// Plays one song that is not in a list.
    fn play_alone(&mut self, t: &Track) {
        let Some(site) = Site::of(&t.uri) else { return self.play_uri(&t.uri) };
        let key = format!("{}:one:{}", site.id(), split(&t.uri).1);
        let l = self.lists.entry(key.clone()).or_default();
        (l.tracks, l.total, l.read) = (vec![t.clone()], 1, Some(std::time::Instant::now()));
        self.play_song(site, &key, 0);
    }

    /// The first songs from everywhere, one site below the other.
    pub fn found_everywhere(&mut self, ui: &mut Ui, words: &str) {
        let keys = lists(words);
        self.want(&keys[0]);
        for (i, key) in keys.iter().enumerate() {
            let site = i.checked_sub(1).map(|i| Site::ALL[i]);
            ui.space(4.0);
            let w = ui.available_width();
            let line = ui.allocate(vec2(w, 26.0));
            let (c, c2) = (ui.surface.text_color(), ui.surface.secondary_color());
            put(ui, line.min.x, line.center().y, site.map_or("Spotify", Site::name), semibold(17.0), c, w - 100.0);
            let id = ui.make_id(("all", i));
            let all = ui.layout_text("Show all", &TextStyle::new(13.0));
            let at = rect(line.max.x - all.size.x - 4.0, line.min.y, all.size.x, 26.0);
            if self.lists.get(key).is_some_and(|l| l.tracks.len() > 4) {
                let b = ui.interact(id, at, Sense::Click);
                ui.painter().text(vec2(at.min.x, line.center().y - all.size.y * 0.5), &all, if b.hovered { c } else { c2 });
                if let Some(n) = ui.access(id, rust_glass::accessibility::Role::Button, at) {
                    n.label(format!("Show all from {}", site.map_or("Spotify", Site::name)));
                }
                if b.hovered {
                    ui.ctx.cursor = Cursor::Pointer;
                }
                if b.clicked {
                    self.search_tab = if i == 0 { 1 } else { i + 4 };
                }
            }
            match site {
                Some(site) => self.found_on(ui, site, words, 4),
                None => {
                    self.songs(ui, key, 4);
                    self.nothing(ui, key);
                }
            }
        }
    }

    fn nothing(&self, ui: &mut Ui, key: &str) -> bool {
        let none = self.lists.get(key).is_some_and(|l| !l.empty_yet() && !l.loading && l.tracks.is_empty() && l.cards.is_empty() && l.error.is_none());
        if none {
            ui.secondary("Nothing found.");
        }
        none
    }

    /// What YouTube or SoundCloud has for these words.
    pub fn found_on(&mut self, ui: &mut Ui, site: Site, words: &str, most: usize) {
        let key = lists(words)[site as usize + 1].clone();
        if site == Site::YouTube && !self.tube.usable() {
            ui.secondary("This needs your free key from Google.");
            if ui.button("Set up YouTube").clicked {
                self.open(Route::Site(site));
            }
            return;
        }
        if !self.lists.contains_key(&key) {
            // It is asked for in a moment.
            ui.secondary("Searching…");
            return;
        }
        self.songs(ui, &key, most);
        let none = self.nothing(ui, &key);
        let cards = self.lists[&key].cards.clone();
        if most == usize::MAX || site == Site::SoundCloud {
            let (id, title) = if site == Site::YouTube { ("f-tube", "Playlists and channels") } else { ("f-cloud", "On SoundCloud") };
            self.shelf(ui, id, title, &key, &cards);
        }
        if site == Site::SoundCloud && (none || most == usize::MAX) {
            self.search_there(ui, words);
        }
    }

    /// Asks for the words once they have been the same for a while.
    pub fn sites_when_ready(&mut self, ctx: &mut Context) {
        let Some(at) = self.settled else { return };
        let wait = Duration::from_millis(1500);
        if at.elapsed() < wait {
            return ctx.request_repaint_after(wait - at.elapsed());
        }
        self.settled = None;
        self.search_sites();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_are_kept_once_and_without_the_steps() {
        let mut all = vec![];
        for (words, at) in [("sade", 10), ("sade kiss", 20), ("Doom", 200), ("SADE KISS", 300), ("sade kiss of life", 400)] {
            remember(&mut all, words, at);
        }
        assert_eq!(all.iter().map(|s| s.words.as_str()).collect::<Vec<_>>(), ["sade kiss of life", "SADE KISS", "Doom"]);
        (0..20).for_each(|i| remember(&mut all, &format!("{i} words"), 1000 + i * 100));
        assert_eq!((all.len(), all[0].words.as_str()), (MOST, "19 words"));
    }
}
