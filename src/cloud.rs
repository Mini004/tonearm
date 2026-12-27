//! SoundCloud in Tonearm's own look. Its API is only for people with a paid plan, but its official
//! player can also tell which songs a playlist or artist has (`cloud.html`). Names and pictures of
//! the lists come from oEmbed, which is there for showing links.

use crate::api::{self, Batch};
use crate::app::{Route, Tonearm};
use crate::deck::{Site, Sound};
use crate::model::{Card, Link, Track, from_address, harmless, names, sound_address, split, text};
use crate::{Msg, Outbox};
use rust_glass::context::HostCommand;
use rust_glass::prelude::*;
use serde_json::Value;
use std::sync::mpsc::{Sender, channel};

pub const SERVER: &str = "https://soundcloud.com/oembed";
/// With the words after it.
const FIND: &str = "soundcloud:find:";
/// The cards on the first page.
const START: &str = "soundcloud:start";
/// SoundCloud's own charts.
const CHARTS: [(&str, &str); 10] = [
    ("all-music-genres", "Top 50"),
    ("new-hot", "New & hot"),
    ("hip-hop", "Hip-hop"),
    ("electronic", "Electronic"),
    ("pop", "Pop"),
    ("r-b", "R&B"),
    ("latin", "Latin"),
    ("rock", "Rock"),
    ("country", "Country"),
    ("folk", "Folk"),
];

fn chart(id: &str) -> String {
    format!("soundcloud:set:music-charts-us/sets/{id}")
}

enum Ask {
    /// The name and picture of these lists.
    Cards(Vec<String>),
    Head(String),
    /// Where a short link from the phone app leads.
    Short(String),
    /// Artists and songs with a name like these words, after the `known` songs.
    Find { key: String, words: String, known: Vec<Track> },
}

pub struct Cloud {
    ask: Sender<Ask>,
}

/// What SoundCloud tells about a page, or nothing if there is none.
fn look_up(http: &ureq::Agent, server: &str, path: &str) -> Value {
    let page = format!("https://soundcloud.com/{path}");
    let answer = http.get(format!("{server}?{}", api::form(&[("format", "json"), ("url", &page)]))).call();
    answer.ok().and_then(|mut a| a.body_mut().read_json().ok()).unwrap_or_default()
}

/// The card for an address, as much of it as SoundCloud tells.
fn card(http: &ureq::Agent, server: &str, uri: &str) -> Card {
    named(uri, &look_up(http, server, split(uri).1))
}

/// Small letters and digits, everything else as a space.
fn simple(s: &str) -> String {
    let one = |c: char| match c {
        'à'..='å' => 'a',
        'ç' => 'c',
        'è'..='ë' => 'e',
        'ì'..='ï' => 'i',
        'ñ' => 'n',
        'ò'..='ö' => 'o',
        'ù'..='ü' => 'u',
        c if c.is_ascii_alphanumeric() => c,
        _ => ' ',
    };
    s.to_lowercase().chars().map(one).collect()
}

/// SoundCloud has no search for apps without its paid plan, but its addresses are made of names:
/// `artist` and `artist/song`. These are the ones the words could belong to, the likeliest first.
fn guesses(words: &str) -> (Vec<String>, Vec<String>) {
    let text = simple(words);
    let parts: Vec<&str> = text.split_whitespace().take(8).collect();
    let n = parts.len();
    let mut names: Vec<&[&str]> = vec![&parts];
    names.extend(parts.split(|p| ["x", "vs", "ft", "feat", "and", "by", "with"].contains(p)));
    names.extend((1..n).rev().map(|k| &parts[..k]));
    names.extend((1..n).filter(|k| n - k > 1 || n == 2).map(|k| &parts[k..]));
    let (mut artists, mut songs): (Vec<String>, Vec<String>) = (vec![], vec![]);
    for p in names.iter().filter(|p| !p.is_empty()) {
        artists.extend([p.concat(), p.join("-")]);
    }
    for k in 1..n.min(4) {
        songs.extend([format!("{}/{}", parts[..k].concat(), parts[k..].join("-")), format!("{}/{}", parts[n - k..].concat(), parts[..n - k].join("-"))]);
    }
    for l in [&mut artists, &mut songs] {
        let mut seen = std::collections::HashSet::new();
        l.retain(|a| seen.insert(a.clone()));
    }
    artists.truncate(14);
    (artists, songs)
}

/// Whether someone called `name` is meant by the address: many short ones belong to somebody else.
fn meant(name: &str, address: &str) -> bool {
    let (name, address) = (simple(name).replace(' ', ""), address.replace('-', ""));
    name.len() > 2 && (name.contains(&address) || address.contains(&name))
}

/// A song from its page. How long it is comes from the player.
fn single(path: &str, v: &Value) -> Option<Track> {
    let id: String = text(v, "/html").split("tracks%2F").nth(1)?.chars().take_while(char::is_ascii_digit).collect();
    let c = named(&sound_address(path), v);
    let artist = Link { name: c.sub, uri: sound_address(path.split('/').next()?) };
    (!id.is_empty()).then(|| Track { uri: format!("soundcloud:track:{id}"), name: c.name, artists: vec![artist], album: Link { name: String::new(), uri: c.uri }, cover: c.cover, ..Track::default() })
}

fn add(to: &mut Vec<Track>, new: impl IntoIterator<Item = Track>) {
    for t in new {
        if !to.iter().any(|o| o.uri == t.uri) {
            to.push(t);
        }
    }
}

/// Whether all the words are in the name of the song or its artist.
fn fits(t: &Track, words: &str) -> bool {
    let all = simple(&format!("{} {}", t.name, names(&t.artists)));
    simple(words).split_whitespace().all(|w| all.contains(w))
}

fn named(uri: &str, v: &Value) -> Card {
    let (title, by) = (text(v, "/title"), text(v, "/author_name"));
    let name = title.strip_suffix(&format!(" by {by}")).unwrap_or(title);
    let known = CHARTS.iter().find(|c| chart(c.0) == uri).map(|c| c.1);
    let picture = text(v, "/thumbnail_url");
    let mut c = Card {
        uri: uri.into(),
        name: known.unwrap_or(if name.is_empty() { split(uri).1 } else { name }).into(),
        cover: if picture.starts_with("http") { vec![(500, picture.into())] } else { vec![] },
        ..Card::default()
    };
    c.sub = if c.round() { "Artist".into() } else if known.is_some() { "Charts".into() } else { by.into() };
    c
}

impl Cloud {
    pub fn new(server: String, out: Outbox) -> Cloud {
        let (ask, rx) = channel::<Ask>();
        std::thread::spawn(move || {
            let http = api::agent();
            while let Ok(a) = rx.recv() {
                match a {
                    Ask::Cards(uris) => {
                        let cards: Vec<Card> = uris.iter().map(|u| card(&http, &server, u)).collect();
                        out.send(Msg::List { key: START.into(), first: true, result: Ok(Batch { total: cards.len(), cards, ..Batch::default() }) });
                    }
                    Ask::Find { key, words, known } => {
                        let (artists, songs) = guesses(&words);
                        let mut b = Batch { tracks: known, ..Batch::default() };
                        add(&mut b.tracks, songs.iter().filter_map(|p| single(p, &look_up(&http, &server, p))));
                        for a in artists {
                            let v = look_up(&http, &server, &a);
                            if b.cards.len() < 4 && meant(text(&v, "/title"), &a) {
                                b.cards.push(named(&sound_address(&a), &v));
                            }
                        }
                        b.total = b.tracks.len();
                        out.send(Msg::List { key, first: true, result: Ok(b) });
                    }
                    Ask::Head(uri) => out.send(Msg::Head(card(&http, &server, &uri))),
                    Ask::Short(code) => {
                        use ureq::ResponseExt;
                        let to = http.get(format!("https://on.soundcloud.com/{code}")).call().ok().and_then(|a| from_address(&a.get_uri().to_string()));
                        out.send(match to.filter(|t| !t.contains(":short:")) {
                            Some(uri) => Msg::Go(uri),
                            None => Msg::Error("This link does not lead to a song on SoundCloud".into()),
                        });
                    }
                }
            }
        });
        Cloud { ask }
    }

    pub fn short(&self, code: &str) {
        let _ = self.ask.send(Ask::Short(code.into()));
    }
}

/// A song as the player describes it.
fn track(s: &Sound) -> Track {
    let page = s.link.strip_prefix("https://soundcloud.com/").and_then(|p| p.split(['?', '#']).next()).filter(|p| p.split('/').all(harmless)).unwrap_or("");
    let artist = page.split('/').next().filter(|a| !a.is_empty()).map(|a| format!("soundcloud:artist:{a}"));
    // The last part of a picture's name is its size.
    let cover = ["t300x300", "t500x500"].iter().zip([300, 500]).map(|(n, w)| (w, s.art.replace("-large.", &format!("-{n}."))));
    Track {
        uri: format!("soundcloud:track:{}", s.id),
        name: s.title.clone(),
        artists: vec![Link { name: s.user.clone(), uri: artist.unwrap_or_default() }],
        // Songs are played by number; this is their page.
        album: Link { name: String::new(), uri: if page.is_empty() { String::new() } else { sound_address(page) } },
        cover: if s.art.starts_with("https://") { cover.collect() } else { vec![] },
        ms: s.ms.clamp(0.0, u32::MAX as f64) as u32,
        ..Track::default()
    }
}

impl Tonearm {
    /// Reads one of SoundCloud's lists.
    pub fn read_sounds(&mut self, key: &str) {
        if key == START {
            let kept = self.settings.soundcloud.iter().map(|p| sound_address(p));
            let all = kept.chain(CHARTS.iter().map(|c| chart(c.0))).collect();
            let _ = self.cloud.ask.send(Ask::Cards(all));
            return;
        }
        if let Some(words) = key.strip_prefix(FIND) {
            let mut known = vec![];
            let all = self.liked.iter().chain(self.lists.iter().filter(|(k, _)| *k != key && Site::of(k) == Some(Site::SoundCloud)).flat_map(|(_, l)| &l.tracks));
            add(&mut known, all.filter(|t| Site::of(&t.uri) == Some(Site::SoundCloud) && fits(t, words)).cloned());
            known.truncate(20);
            let _ = self.cloud.ask.send(Ask::Find { key: key.into(), words: words.into(), known });
            return;
        }
        if self.lists.get(key).is_none_or(|l| l.head.is_none()) {
            let _ = self.cloud.ask.send(Ask::Head(key.into()));
        }
        let path = split(key).1.to_owned();
        self.deck(Site::SoundCloud).call(format!("look('{path}')"));
    }

    pub fn sounds_known(&mut self, path: &str, sounds: Option<Vec<Sound>>, done: bool) {
        let key = sound_address(path);
        let Some(sounds) = sounds else {
            // Another list was wanted before this one was complete. It is read again when it is opened.
            if let Some(l) = self.lists.get_mut(&key) {
                (l.loading, l.read) = (false, None);
            }
            return;
        };
        let tracks: Vec<Track> = sounds.iter().map(track).collect();
        self.arrived(key.clone(), true, Ok(Batch { total: tracks.len(), tracks, ..Batch::default() }));
        if let Some(l) = self.lists.get_mut(&key) {
            l.loading = !done;
        }
    }

    /// A list was read. The songs of the artist that was found belong to what was found, those with all
    /// the words first.
    pub fn sounds_found(&mut self, key: &str) {
        let find = format!("{FIND}{}", self.words);
        let Some(artist) = self.lists.get(&find).and_then(|l| l.cards.first()).map(|c| c.uri.clone()) else { return };
        if key == find && self.route == Route::Search {
            self.want(&artist);
        }
        if key != find && key != artist {
            return;
        }
        let mut songs = self.lists.get(&artist).map(|l| l.tracks.clone()).unwrap_or_default();
        songs.sort_by_key(|t| !fits(t, &self.words));
        if let Some(l) = self.lists.get_mut(&find) && !songs.is_empty() {
            add(&mut l.tracks, songs);
            if self.of_search(&find) {
                self.note_songs();
            }
        }
    }

    /// For what cannot be found from here.
    pub fn search_there(&self, ui: &mut Ui, words: &str) {
        ui.secondary("SoundCloud only lets Tonearm find artists and songs by their exact name. Its website finds more: copy a link from there into the field above.");
        if ui.button("Search in the browser").clicked {
            ui.ctx.host_commands.push(HostCommand::OpenUrl(format!("https://soundcloud.com/search?{}", api::form(&[("q", words)]))));
        }
    }

    pub fn head_known(&mut self, c: Card) {
        if let Some(l) = self.lists.get_mut(&c.uri) {
            l.head = Some(c);
        }
    }

    /// Whether this list is on the user's first page.
    pub fn is_kept(&self, uri: &str) -> bool {
        self.settings.soundcloud.iter().any(|p| *p == split(uri).1)
    }

    pub fn keep(&mut self, uri: &str, on: bool) {
        let path = split(uri).1.to_owned();
        self.settings.soundcloud.retain(|p| *p != path);
        if on {
            self.settings.soundcloud.insert(0, path);
        }
        self.lists.remove(START);
    }

    /// The words from the search field: a link or an artist. SoundCloud has no search without its paid plan.
    pub fn find_sounds(&mut self, words: &str) {
        let name: String = words.to_lowercase().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if !name.is_empty() {
            self.open_uri(&format!("soundcloud:artist:{name}"));
        }
    }

    pub fn cloud_page(&mut self, ui: &mut Ui) {
        ui.heading("SoundCloud");
        self.want(START);
        let cards = self.lists[START].cards.clone();
        let n = self.settings.soundcloud.len().min(cards.len());
        if n > 0 {
            self.shelf(ui, "sc-kept", "Yours", START, &cards[..n]);
        } else {
            ui.secondary("Paste a link to a playlist, song or profile into the field above. A heart keeps it here.");
        }
        self.shelf(ui, "sc-charts", "Charts", START, &cards[n..]);
        ui.space(6.0);
        ui.subheading("Top 50");
        let key = chart(CHARTS[0].0);
        self.want(&key);
        self.site_songs(ui, Site::SoundCloud, &key);
        self.source(ui, Site::SoundCloud);
    }

    /// After a name that is not an artist's.
    pub fn not_there(&mut self, ui: &mut Ui, uri: &str) {
        ui.secondary("SoundCloud has nothing at this address. Its search is only for apps of people with its paid plan, so the name has to be as in the link.");
        if ui.button("Search in the browser").clicked {
            let q = api::form(&[("q", split(uri).1)]);
            ui.ctx.host_commands.push(HostCommand::OpenUrl(format!("https://soundcloud.com/search?{q}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn addresses_are_made_from_words() {
        let (artists, songs) = guesses("MF Doom x Sadé");
        assert_eq!(artists[..5], ["mfdoomxsade", "mf-doom-x-sade", "mfdoom", "mf-doom", "sade"]);
        assert!(songs.contains(&"mfdoom/x-sade".to_owned()));
        assert!(guesses("doomsday mf doom").1.contains(&"mfdoom/doomsday".to_owned()) && guesses("  ").0.is_empty());
        assert!(meant("MF DOOM", "mf-doom") && meant("sadé", "sade") && !meant("markus", "mfdoom") && !meant("", "x"));
        let v = json!({"title": "Flickermood by Forss", "author_name": "Forss", "html": "<iframe src=\"https://w.soundcloud.com/player/?url=https%3A%2F%2Fapi.soundcloud.com%2Ftracks%2F293&show_artwork=true\">"});
        let t = single("forss/flickermood", &v).unwrap();
        assert_eq!((t.uri.as_str(), t.name.as_str(), t.artists[0].uri.as_str(), t.album.uri.as_str()), ("soundcloud:track:293", "Flickermood", "soundcloud:artist:forss", "soundcloud:song:forss/flickermood"));
        assert!(single("forss", &json!({"html": "users%2F1"})).is_none() && fits(&t, "forss FLICKER") && !fits(&t, "forss doom"));
    }

    #[test]
    fn songs_and_lists_get_their_names() {
        let s = Sound { id: 293, title: "Flickermood".into(), user: "Forss".into(), art: "https://i1.sndcdn.com/artworks-1-large.jpg".into(), ms: 213_890.4, link: "https://soundcloud.com/forss/flickermood?x=1".into() };
        let t = track(&s);
        assert_eq!((t.uri.as_str(), t.ms, t.artists[0].uri.as_str(), t.album.uri.as_str()), ("soundcloud:track:293", 213_890, "soundcloud:artist:forss", "soundcloud:song:forss/flickermood"));
        assert_eq!(t.cover[1], (500, "https://i1.sndcdn.com/artworks-1-t500x500.jpg".to_owned()));
        assert_eq!(track(&Sound { link: "https://soundcloud.com/a'b/c".into(), ..s }).artists[0].uri, "");
        let c = named("soundcloud:set:forss/sets/soulhack", &json!({"title": "Soulhack by Forss", "author_name": "Forss", "thumbnail_url": "https://x"}));
        assert_eq!((c.name.as_str(), c.sub.as_str()), ("Soulhack", "Forss"));
        assert_eq!(named("soundcloud:artist:forss", &Value::Null).name, "forss");
        assert_eq!(named(&chart("r-b"), &Value::Null).name, "R&B");
    }
}
