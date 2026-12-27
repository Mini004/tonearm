//! Plays a list with songs of Spotify, YouTube and SoundCloud in one order. Each has its own player,
//! so Tonearm hands over from one to the next. Spotify gets as many of its songs in a row as there
//! are, which keeps them without a gap.

use crate::Msg;
use crate::api::Job;
use crate::app::Tonearm;
use crate::deck::Site;
use crate::liked::ALL;
use crate::model::{Link, Track, split};
use crate::player::{Cmd, Now, Repeat};
use std::time::{Duration, Instant};

/// How long before the end of a song on Spotify the next player begins to load.
const EARLY: u32 = 500;

pub struct Mixed {
    pub tracks: Vec<Track>,
    pub at: usize,
    /// The part that Spotify was given in one go.
    start: usize,
    end: usize,
    shuffled: bool,
    /// Spotify was asked for a song and has not reported it yet.
    asked: Option<Instant>,
    /// When the song began.
    since: Instant,
    /// When to look whether it is over.
    turn: Option<Instant>,
}

impl Mixed {
    fn last_in_part(&self) -> bool {
        self.at + 1 >= self.end
    }
}

/// Spotify may play another edition of a song than the one that was asked for.
fn same(a: &Track, b: &Track) -> bool {
    let artist = |t: &Track| t.artists.first().map(|a| a.name.clone());
    a.uri == b.uri || a.name == b.name && artist(a) == artist(b)
}

fn random(below: usize) -> usize {
    let mut b = [0; 8];
    let _ = getrandom::fill(&mut b);
    (u64::from_le_bytes(b) % below.max(1) as u64) as usize
}

fn shuffle(t: &mut [Track]) {
    for i in (1..t.len()).rev() {
        t.swap(i, random(i + 1));
    }
}

impl Tonearm {
    /// Plays Liked Songs from this song on.
    pub fn play_liked_from(&mut self, track: Option<&str>) {
        let Some(mut tracks) = self.lists.get(ALL).map(|l| l.tracks.clone()).filter(|t| !t.is_empty()) else { return };
        let shuffled = self.now.shuffle;
        let mut at = track.and_then(|u| tracks.iter().position(|t| t.uri == u)).unwrap_or(if shuffled { random(tracks.len()) } else { 0 });
        if shuffled {
            tracks.swap(0, at);
            shuffle(&mut tracks[1..]);
            at = 0;
        }
        self.mixed = Some(Mixed { tracks, at, start: at, end: at, shuffled, asked: None, since: Instant::now(), turn: None });
        self.play_mixed(at);
    }

    pub fn play_mixed(&mut self, to: usize) {
        let volume = self.current().volume;
        let Some(m) = &mut self.mixed else { return };
        let Some(t) = m.tracks.get(to).cloned() else { return };
        (m.at, m.start, m.end, m.since, m.turn, m.asked) = (to, to, to + 1, Instant::now(), None, None);
        let near = to + 20 > m.tracks.len();
        if let Some(site) = Site::of(&t.uri) {
            let tracks = m.tracks.clone();
            let d = self.deck(site);
            d.take(tracks, Link { name: "Liked Songs".into(), uri: "liked".into() }, volume);
            self.start_song(site, to, format!("load('{}')", split(&t.uri).1));
        } else {
            if !self.check_ready() {
                self.mixed = None;
                return;
            }
            let Some(m) = &mut self.mixed else { return };
            // Shuffled by Tonearm, so Spotify must not do it once more.
            let most = if m.shuffled { 1 } else { 100 };
            let uris: Vec<String> = m.tracks[to..].iter().take(most).map(|t| t.uri.clone()).take_while(|u| Site::of(u).is_none()).collect();
            (m.end, m.asked) = (to + uris.len(), Some(Instant::now()));
            self.job(Job::Play { context: String::new(), uris, start: t.uri.clone(), device: self.settings.playback.device.clone() });
            self.hush(None);
            self.last = None;
            if self.now.volume != volume {
                self.now.volume = volume;
                self.send(Cmd::Volume(volume));
            }
            self.now.track = Some(t);
            self.now.tell(true, 0);
        }
        self.show_mixed();
        if near {
            self.more("liked");
        }
    }

    /// The song after this one. `over`: this one has come to its end.
    pub fn next_mixed(&mut self, over: bool) {
        // YouTube has to be seen, and the window should not come up by itself.
        let hidden = self.hidden() && !self.decks[Site::YouTube as usize].view.popped();
        let Some(m) = &self.mixed else { return };
        let good = |i: &usize| !(hidden && Site::of(&m.tracks[*i].uri) == Some(Site::YouTube));
        let to = match self.now.repeat {
            Repeat::Song if over => Some(m.at),
            Repeat::List => (m.at + 1..m.tracks.len()).chain(0..=m.at).find(good),
            _ => (m.at + 1..m.tracks.len()).find(good),
        };
        match (to, self.last) {
            (Some(i), _) => self.play_mixed(i),
            (None, Some(site)) if over => self.deck(site).now.tell(false, 0),
            (None, Some(_)) => {}
            (None, None) => {
                // The end of the list. Spotify goes on as the user has set it there.
                self.mixed = None;
                if !over {
                    self.send(Cmd::Next);
                }
            }
        }
    }

    /// The buttons while Spotify plays its part. Returns `true` if that is all there is to do.
    pub fn bar_mixed(&mut self, c: &Cmd) -> bool {
        let ms = self.now.position_ms();
        let Some(m) = &self.mixed else { return false };
        match c {
            Cmd::Next if m.last_in_part() || m.asked.is_some() => self.next_mixed(false),
            Cmd::Previous if m.at == m.start && m.at > 0 && ms < 3000 => self.play_mixed(m.at - 1),
            _ => return false,
        }
        true
    }

    /// Puts a song after the current one.
    pub fn queue_mixed(&mut self, t: Track) {
        if let Some(m) = &mut self.mixed {
            m.tracks.insert(m.at + 1, t);
            m.end = m.at + 1;
            self.show_mixed();
            self.watch_end();
        }
    }

    /// Liked Songs has grown.
    pub fn mixed_grown(&mut self) {
        let (Some(m), Some(l)) = (&mut self.mixed, self.lists.get(ALL)) else { return };
        let oldest = m.tracks.iter().map(|t| t.added).min().unwrap_or(0);
        let mut new: Vec<Track> = l.tracks.iter().filter(|t| t.added < oldest).cloned().collect();
        if m.shuffled {
            shuffle(&mut new);
        }
        m.tracks.extend(new);
        self.show_mixed();
    }

    /// Lets the player bar and the queue show this list instead of what a single player knows.
    fn show_mixed(&mut self) {
        let Some(m) = &self.mixed else { return };
        let next: Vec<Track> = m.tracks[m.at + 1..].iter().take(100).cloned().collect();
        if self.last.is_none() {
            (self.now.upcoming, self.now.context) = (next, Link { name: "Liked Songs".into(), uri: "liked".into() });
        } else if let Some(site) = self.last {
            self.decks[site as usize].now.upcoming = next;
        }
    }

    /// Spotify's player has news. `before` is what was known until then.
    pub fn mixed_heard(&mut self, before: &Now) {
        let shuffled = self.now.shuffle;
        let Some(m) = &mut self.mixed else { return };
        if m.shuffled != shuffled {
            m.shuffled = shuffled;
            let now = m.tracks[m.at].clone();
            if shuffled {
                shuffle(&mut m.tracks[m.at + 1..]);
            } else if let Some(l) = self.lists.get(ALL) && let Some(i) = l.tracks.iter().position(|t| t.uri == now.uri) {
                (m.tracks, m.at) = (l.tracks.clone(), i);
            }
            (m.start, m.end) = (m.at, m.at + 1);
        }
        if self.last.is_some() {
            return self.show_mixed();
        }
        let near = |n: &Now| n.track.as_ref().is_some_and(|t| t.ms > 0 && n.position_ms() + 2500 >= t.ms);
        let ended = before.playing() && near(before) && m.last_in_part() && m.asked.is_none();
        let track = self.now.track.as_ref();
        if track.is_some_and(|t| same(t, &m.tracks[m.at])) {
            m.asked = None;
            if ended && !self.now.playing() {
                return self.next_mixed(true);
            }
        } else if m.asked.is_some_and(|a| a.elapsed() < Duration::from_secs(10)) {
            // Still about the song before.
            self.now.track = Some(m.tracks[m.at].clone());
            self.now.tell(true, 0);
        } else if let Some(i) = track.and_then(|t| (m.at + 1..m.end).chain(m.start..m.at).find(|i| same(t, &m.tracks[*i]))) {
            (m.at, m.since, m.turn) = (i, Instant::now(), None);
        } else if ended {
            return self.next_mixed(true);
        } else {
            // The user has picked something else.
            self.mixed = None;
            return;
        }
        self.show_mixed();
        self.watch_end();
    }

    /// Sees to it that the next player begins when Spotify's part is over.
    fn watch_end(&mut self) {
        let left = self.now.track.as_ref().map_or(0, |t| t.ms).saturating_sub(self.now.position_ms() + EARLY);
        let Some(m) = &mut self.mixed else { return };
        if self.last.is_some() || !self.now.playing() || !m.last_in_part() || m.asked.is_some() || self.now.repeat == Repeat::Song {
            return;
        }
        // Right after a change the position can still be that of the song before.
        let wait = Duration::from_millis(left as u64).max(Duration::from_secs(3).saturating_sub(m.since.elapsed()));
        let due = Instant::now() + wait;
        if m.turn.is_none_or(|t| t.max(due) - t.min(due) > Duration::from_millis(200)) {
            m.turn = Some(due);
            let out = self.out().clone();
            std::thread::spawn(move || {
                std::thread::sleep(wait);
                out.send(Msg::Turn);
            });
        }
    }

    /// The time `watch_end` has set, or one that was changed since.
    pub fn turn(&mut self) {
        let left = self.now.track.as_ref().map_or(0, |t| t.ms).saturating_sub(self.now.position_ms());
        let Some(m) = &mut self.mixed else { return };
        if m.turn.is_none_or(|t| t > Instant::now()) {
            return;
        }
        m.turn = None;
        if self.last.is_none() && self.now.playing() && m.last_in_part() && m.asked.is_none() && self.now.repeat != Repeat::Song && left <= EARLY + 200 {
            self.next_mixed(true);
        } else {
            self.watch_end();
        }
    }

    /// Plays the song that is `n` after the current one.
    pub fn skip_to(&mut self, n: usize) {
        if let Some(m) = &self.mixed {
            self.play_mixed(m.at + n);
        } else if let Some(site) = self.last {
            self.step_by(site, n);
        } else {
            // The queue is the player's own, so the way to a later song is past the others.
            for _ in 0..n {
                self.send(Cmd::Next);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffling_keeps_every_song() {
        let song = |n: usize| Track { uri: n.to_string(), name: n.to_string(), ..Track::default() };
        let all: Vec<Track> = (0..50).map(song).collect();
        let mut t = all.clone();
        shuffle(&mut t);
        assert_ne!(t, all);
        t.sort_by_key(|t| t.uri.parse::<usize>().unwrap());
        assert_eq!(t, all);
        assert!(same(&song(1), &Track { uri: "other edition".into(), ..song(1) }) && !same(&song(1), &song(2)));
    }
}
