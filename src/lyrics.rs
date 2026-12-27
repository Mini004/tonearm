//! Lyrics from LRCLIB, a free collection that anyone can read and add to. It is only asked about a
//! song while its lyrics are on screen, and what it answers is kept on this PC.

use crate::model::{Track, split, text};
use crate::{Msg, Outbox, api};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

pub const SERVER: &str = "https://lrclib.net";

#[derive(Clone, Debug, PartialEq)]
pub enum Lyrics {
    Loading,
    /// Lines with the millisecond each one begins.
    Timed(Vec<(u32, String)>),
    Plain(Vec<String>),
    Instrumental,
    Missing,
    Failed(String),
}

/// Starts the thread that looks up songs, one after the other.
pub fn start(server: String, dir: PathBuf, out: Outbox) -> Sender<Track> {
    let (tx, rx) = channel::<Track>();
    std::thread::spawn(move || {
        let http = api::agent();
        while let Ok(mut t) = rx.recv() {
            // Songs that were skipped meanwhile need no answer.
            while let Ok(newer) = rx.try_recv() {
                t = newer;
            }
            let (lyrics, wait) = match find(&http, &server, &dir, &t) {
                Ok(l) => (l, 0),
                Err((e, wait)) => (Lyrics::Failed(e), wait),
            };
            out.send(Msg::Lyrics(t.uri, lyrics));
            std::thread::sleep(Duration::from_secs(wait));
        }
    });
    tx
}

/// An error comes with the seconds the server wants to be left alone.
fn find(http: &ureq::Agent, server: &str, dir: &Path, t: &Track) -> Result<Lyrics, (String, u64)> {
    let id = split(&t.uri).1;
    // Only Spotify's own ids are safe as file names.
    let file = id.bytes().all(|b| b.is_ascii_alphanumeric()).then(|| dir.join(format!("{id}.json")));
    let kept = file.as_ref().and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    if let Some(l) = kept.map(|v| read(&v)).filter(|l| *l != Lyrics::Missing) {
        return Ok(l);
    }
    let artist = t.artists.first().map_or("", |a| a.name.as_str());
    let seconds = (t.ms as f64 / 1000.0).round();
    let exact = api::form(&[("track_name", &t.name), ("artist_name", artist), ("duration", &seconds.to_string())]);
    let mut found = ask(http, &format!("{server}/api/get?{exact}"))?;
    if found.as_ref().is_none_or(|v| read(v) == Lyrics::Missing) {
        // The server asks for a pause between two questions.
        std::thread::sleep(Duration::from_millis(300));
        let near = api::form(&[("track_name", short(&t.name)), ("artist_name", artist)]);
        found = ask(http, &format!("{server}/api/search?{near}"))?.and_then(|v| best(&v, seconds));
    }
    let Some(v) = found else { return Ok(Lyrics::Missing) };
    let lyrics = read(&v);
    if let Some(f) = file.filter(|_| lyrics != Lyrics::Missing) {
        // Without the copy the song is looked up again next time.
        let _ = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(f, v.to_string()));
    }
    Ok(lyrics)
}

/// `None` if the server does not know the song.
fn ask(http: &ureq::Agent, url: &str) -> Result<Option<Value>, (String, u64)> {
    let sent = http.get(url).header("User-Agent", "desktop-lyrics/1.0").call();
    let mut answer = sent.map_err(|_| ("The lyrics server cannot be reached".to_owned(), 0))?;
    match answer.status().as_u16() {
        200 => answer.body_mut().read_json().map(Some).map_err(|_| ("The lyrics server sent something odd".into(), 0)),
        // 400 is for songs longer than an hour.
        400 | 404 => Ok(None),
        _ => {
            let wait = answer.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
            Err(("The lyrics server is busy".into(), wait.unwrap_or(5).min(120)))
        }
    }
}

/// The name without what is added in brackets or after a dash: "Song (feat. X)", "Song - 2015 Remaster".
fn short(name: &str) -> &str {
    let end = [" (", " [", " - "].iter().filter_map(|s| name.find(s)).filter(|i| *i > 0).min();
    &name[..end.unwrap_or(name.len())]
}

/// Of the songs found, the one of the same length, with timed lines if there is one.
fn best(found: &Value, seconds: f64) -> Option<Value> {
    let off = |v: &Value| (v["duration"].as_f64().unwrap_or(f64::MAX) - seconds).abs();
    let rank = |v: &Value| (!matches!(read(v), Lyrics::Timed(_)), off(v));
    let good = found.as_array()?.iter().filter(|v| off(v) <= 3.0 && read(v) != Lyrics::Missing);
    good.min_by(|a, b| rank(a).partial_cmp(&rank(b)).unwrap_or(std::cmp::Ordering::Equal)).cloned()
}

fn read(v: &Value) -> Lyrics {
    let timed = timed(text(v, "/syncedLyrics"));
    let plain = text(v, "/plainLyrics").trim();
    if !timed.is_empty() {
        Lyrics::Timed(timed)
    } else if !plain.is_empty() {
        Lyrics::Plain(plain.lines().map(|l| l.trim().to_owned()).collect())
    } else if v["instrumental"] == true {
        Lyrics::Instrumental
    } else {
        Lyrics::Missing
    }
}

/// Reads lines like `[01:23.45]words`. One line may have several times.
fn timed(s: &str) -> Vec<(u32, String)> {
    let mut lines = Vec::new();
    for line in s.lines() {
        let (mut rest, mut times) = (line.trim(), Vec::new());
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let Some(ms) = time(tag) else { break };
            times.push(ms);
            rest = after.trim();
        }
        lines.extend(times.into_iter().map(|ms| (ms, rest.to_owned())));
    }
    lines.sort_by_key(|l| l.0);
    lines
}

fn time(tag: &str) -> Option<u32> {
    let (m, s) = tag.split_once(':')?;
    let (m, s) = (m.parse::<u32>().ok().filter(|m| *m < 1000)?, s.parse::<f64>().ok().filter(|s| (0.0..60.0).contains(s))?);
    Some(m * 60_000 + (s * 1000.0).round() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn timed_lines_are_read() {
        let l = timed("[ar:Someone]\n[00:12.50] one\n[01:02.345]two\n[00:05.00][00:20.00]again\n[00:30]\n[99999999999:00]x\n[00:nan]x\n[00:7");
        let want = [(5000, "again"), (12_500, "one"), (20_000, "again"), (30_000, ""), (62_345, "two")];
        assert_eq!(l, want.map(|(t, s)| (t, s.to_owned())));
    }

    #[test]
    fn the_song_of_the_same_length_wins() {
        let song = |d: f64, timed: &str, plain: &str| json!({"duration": d, "syncedLyrics": timed, "plainLyrics": plain});
        let all = json!([song(250.0, "[00:01.00]live", ""), song(200.0, "", "plain"), song(202.0, "[00:01.00]timed", "timed"), song(200.0, "", "")]);
        assert_eq!(read(&best(&all, 200.4).unwrap()), Lyrics::Timed(vec![(1000, "timed".into())]));
        assert_eq!(best(&all, 100.0), None);
        assert_eq!(best(&json!({"message": "odd"}), 100.0), None);
        assert_eq!(read(&json!({"instrumental": true, "syncedLyrics": null})), Lyrics::Instrumental);
        for (name, want) in [("Song (feat. X)", "Song"), ("Song - 2015 Remaster", "Song"), ("(Intro) Song", "(Intro) Song"), ("Año", "Año")] {
            assert_eq!(short(name), want);
        }
    }
}
