//! Liked Songs with those of YouTube and SoundCloud among them. Spotify only takes its own, so the
//! others are kept on this PC, in `data\liked.json`.

use crate::Msg;
use crate::app::Tonearm;
use crate::deck::Site;
use crate::model::{Track, harmless, split};
use std::path::Path;
use std::time::{Instant, SystemTime};

const FILE: &str = "liked.json";

/// Everything that is liked, wherever it is from. `liked` alone is Spotify's part.
pub const ALL: &str = "liked:all";

/// Whether this is a single song of another site.
fn is_song(uri: &str) -> bool {
    let (kind, id) = split(uri);
    Site::of(uri).is_some() && ["video", "track"].contains(&kind) && harmless(id)
}

/// Newest first. A file that cannot be read is put aside, so that the next heart does not replace it.
pub fn load(dir: &Path) -> Result<Vec<Track>, String> {
    let file = dir.join(FILE);
    let text = match std::fs::read(&file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        other => other.map_err(|e| e.to_string())?,
    };
    match serde_json::from_slice::<Vec<Track>>(&text) {
        Ok(mut l) => {
            l.retain(|t| is_song(&t.uri));
            // Version 0.7 did not note the time.
            let time = std::fs::metadata(&file).and_then(|m| m.modified()).map_or(0, seconds);
            l.iter_mut().filter(|t| t.added == 0).for_each(|t| t.added = time);
            Ok(l)
        }
        Err(_) => std::fs::rename(&file, dir.join("liked-broken.json")).map(|()| vec![]).map_err(|e| e.to_string()),
    }
}

fn seconds(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Both parts by the time of their hearts, newest first. While Spotify has `more` to come, what is
/// older than its last song waits, so that nothing moves later.
fn merge(spotify: &[Track], here: &[Track], more: bool) -> Vec<Track> {
    let mut here = here.to_vec();
    here.sort_by_key(|t| std::cmp::Reverse(t.added));
    let mut here = here.into_iter().peekable();
    let mut all = Vec::with_capacity(spotify.len() + here.len());
    for t in spotify {
        while let Some(h) = here.next_if(|h| h.added >= t.added) {
            all.push(h);
        }
        all.push(t.clone());
    }
    if !more {
        all.extend(here);
    }
    all
}

fn save(dir: &Path, liked: &[Track]) -> Result<(), String> {
    let text = serde_json::to_vec_pretty(liked).map_err(|e| e.to_string())?;
    let part = dir.join(format!("{FILE}.part"));
    std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&part, text)).and_then(|()| std::fs::rename(part, dir.join(FILE))).map_err(|e| e.to_string())
}

impl Tonearm {
    /// The heart of a song that is not Spotify's. `None` for anything else.
    pub fn liked_here(&self, uri: &str) -> Option<bool> {
        is_song(uri).then(|| self.liked.iter().any(|t| t.uri == uri))
    }

    // shortcut: names and pictures stay as they were when the heart was pressed, until somebody misses new ones.
    pub fn like(&mut self, uri: &str, on: bool) {
        // With none, the file may have been busy at the start.
        let read = if self.liked.is_empty() { load(&self.dir) } else { Ok(self.liked.clone()) };
        let mut liked = match read {
            Ok(l) => l,
            Err(e) => return self.out().send(Msg::Error(format!("Liked Songs could not be read: {e}"))),
        };
        liked.retain(|t| t.uri != uri);
        if on {
            // A mix from a pasted link has no name for its video in the first moment.
            let known = self.lists.values().flat_map(|l| &l.tracks).chain(&self.current().track).find(|t| t.uri == uri && !t.artists.is_empty());
            let Some(mut t) = known.cloned() else {
                return self.out().send(Msg::Error("Its name is not known yet, please try again".into()));
            };
            t.added = seconds(SystemTime::now());
            liked.insert(0, t);
        }
        if let Err(e) = save(&self.dir, &liked) {
            return self.out().send(Msg::Error(format!("Liked Songs could not be saved: {e}")));
        }
        self.liked = liked;
        self.merge_liked();
    }

    /// Puts Liked Songs together again after one of its parts has changed.
    pub fn merge_liked(&mut self) {
        let part = self.lists.get("liked");
        let tracks = merge(part.map_or(&[], |l| &l.tracks), &self.liked, part.is_some_and(|l| l.has_more()));
        let l = self.lists.entry(ALL.into()).or_default();
        (l.total, l.tracks, l.read) = (tracks.len(), tracks, Some(Instant::now()));
        self.mixed_grown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Link;

    #[test]
    fn liked_songs_read_back_and_a_broken_file_is_not_lost() {
        let dir = std::env::temp_dir().join(format!("tonearm-liked-{}", std::process::id()));
        assert_eq!(load(&dir), Ok(vec![]));
        let song = |uri: &str| Track { uri: uri.into(), name: "“A”\n".into(), artists: vec![Link { name: "B".into(), uri: String::new() }], cover: vec![(300, "https://x/y.jpg".into())], ms: 5, added: 9, ..Track::default() };
        let all = [song("youtube:video:a-_1"), song("soundcloud:track:7")];
        save(&dir, &all).unwrap();
        assert_eq!(load(&dir).unwrap(), all);
        // The number goes into a script.
        save(&dir, &[song("youtube:video:a')"), song("spotify:track:x"), song("youtube:playlist:x"), all[1].clone()]).unwrap();
        assert_eq!(load(&dir).unwrap(), all[1..]);
        std::fs::write(dir.join(FILE), "[{").unwrap();
        assert_eq!(load(&dir), Ok(vec![]));
        assert_eq!(std::fs::read(dir.join("liked-broken.json")).unwrap(), b"[{");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_songs_have_this_heart() {
        assert!(is_song("soundcloud:track:12") && !is_song("soundcloud:set:a/sets/b") && !is_song("spotify:track:x"));
    }

    #[test]
    fn hearts_are_in_the_order_they_were_given() {
        let song = |uri: &str, added| Track { uri: uri.into(), added, ..Track::default() };
        let (spotify, here) = ([song("s9", 9), song("s5", 5)], [song("y3", 3), song("y7", 7), song("y9", 9)]);
        let order = |more| merge(&spotify, &here, more).iter().map(|t| t.uri.clone()).collect::<Vec<_>>();
        assert_eq!(order(false), ["y9", "s9", "y7", "s5", "y3"]);
        assert_eq!(order(true), ["y9", "s9", "y7", "s5"]);
        assert_eq!(merge(&[], &here, false).len(), 3);
    }
}
