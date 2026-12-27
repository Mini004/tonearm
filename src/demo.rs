//! `tonearm --demo` and the tests: a made-up Spotify on this PC, with invented music and no sound.
//! The app talks to it exactly as it talks to the real one.

use serde_json::{Value, json};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tungstenite::{Error as WsError, Message};

const ARTISTS: [&str; 9] = [
    "Paper Harbor", "Nova Lindqvist", "The Quiet Engines", "Marlow & Finch", "Saffron Tide", "Kiko Verano", "Glass Meridian", "Old Town Radio", "Ines Halloran",
];
const FIRST: [&str; 13] =
    ["Slow", "Golden", "Paper", "Midnight", "Hollow", "Electric", "Silver", "Distant", "Borrowed", "Tender", "Northern", "Velvet", "Broken"];
const SECOND: [&str; 11] =
    ["Rivers", "Signals", "Summer", "Machines", "Letters", "Harbor", "Echoes", "Gardens", "Static", "Horizon", "Dancers"];
const PLAYLISTS: [&str; 7] =
    ["Late Night Drive", "Focus, No Words", "Kitchen Disco", "Rainy Sunday", "Gym, Loud", "Songs for the Train", "2026 in One List"];
const VIDEOS: [&str; 10] = ["M7lc1UVf-VE", "aqz-KE-bpKQ", "demo-000002", "demo-000003", "demo-000004", "demo-000005", "demo-000006", "demo-000007", "demo-000008", "demo-000009"];
/// Songs per album, albums per artist.
const SONGS: usize = 9;
const ALBUMS: usize = 5;

fn title(n: usize) -> String {
    format!("{} {}", FIRST[n % 13], SECOND[(n / 13 + n * 7) % 11])
}

struct World {
    base: String,
    /// Addresses of what the user has saved, newest first.
    saved: Vec<String>,
    playlists: Vec<(String, String, Vec<usize>)>,
    /// Requests so far, for the tests.
    log: Vec<String>,
}

/// Stands for the DJ talking, among the numbers of songs.
const TALK: usize = usize::MAX;

fn uri(kind: &str, n: usize) -> String {
    format!("spotify:{kind}:demo{kind}{n:09}")
}

/// The number at the end of an address or id.
fn number(id: &str) -> usize {
    id.get(id.len().saturating_sub(9)..).and_then(|d| d.parse().ok()).unwrap_or(0)
}

impl World {
    fn cover(&self, seed: usize) -> Value {
        [640, 300, 64].iter().map(|s| json!({"url": format!("{}/cover/{seed}/{s}", self.base), "width": s, "height": s})).collect()
    }

    fn artist(&self, a: usize) -> Value {
        json!({"type": "artist", "uri": uri("artist", a), "id": uri("artist", a)[15..], "name": ARTISTS[a % 9], "images": self.cover(500 + a)})
    }

    fn album(&self, n: usize) -> Value {
        json!({"type": "album", "uri": uri("album", n), "name": title(n * 5 + 2), "images": self.cover(n), "artists": [self.artist(n / ALBUMS)],
            "album_type": if n % ALBUMS > 2 { "single" } else { "album" }, "release_date": format!("{}-05-01", 2026 - n % ALBUMS), "total_tracks": SONGS})
    }

    fn track(&self, n: usize) -> Value {
        if n == TALK {
            return json!({"duration_ms": 0});
        }
        json!({"type": "track", "uri": uri("track", n), "name": title(n), "duration_ms": 95_000 + n * 7919 % 170_000, "explicit": n % 6 == 0,
            "artists": [self.artist(n / SONGS / ALBUMS)], "album": self.album(n / SONGS)})
    }

    fn playlist(&self, id: &str) -> Value {
        let (id, name, songs) = self.playlists.iter().find(|p| p.0 == id).cloned().unwrap_or_default();
        let mine = number(&id) != 1;
        json!({"type": "playlist", "uri": format!("spotify:playlist:{id}"), "name": name, "description": "Made up for the demo &amp; <b>not real</b>",
            "owner": {"id": if mine { "me" } else { "other" }, "display_name": if mine { "Demo Listener" } else { "Someone Else" }},
            "images": self.cover(900 + number(&id)), "items": {"total": songs.len()}})
    }

    /// A playlist or channel of YouTube.
    fn site(&self, n: usize, name: &str) -> Value {
        json!({"id": format!("PLdemo{n}"), "contentDetails": {"itemCount": 12, "relatedPlaylists": {"uploads": "UUdemo"}}, "snippet": {"title": name, "channelTitle": ARTISTS[n % 9],
            "resourceId": {"channelId": format!("UCdemo{n}")}, "thumbnails": {"medium": {"url": format!("{}/cover/{}/300", self.base, 400 + n)}}}})
    }

    /// The same song as the player describes it.
    fn entity(&self, n: usize) -> Value {
        if n == TALK {
            return json!({"uri": "spotify:media:demo", "entity_type": "unknown", "decorations": {"playback": {"duration_ms": 0}}});
        }
        let t = self.track(n);
        let e = |v: &Value| json!({"uri": v["uri"], "decorations": {"identity": {"name": v["name"]}}});
        let cover: Vec<Value> = [("large", 0), ("default", 1), ("small", 2)].iter().map(|(s, i)| json!({"size": s, "url": t["album"]["images"][i]["url"]})).collect();
        json!({"uri": t["uri"], "entity_type": "track", "decorations": {"identity": {"name": t["name"]}, "visual_identity": {"cover": cover},
            "parent": {"entity": e(&t["album"])}, "creators": [{"entity": e(&t["artists"][0])}], "playback": {"duration_ms": t["duration_ms"],
            "content_ratings": if t["explicit"] == true { json!(["explicit"]) } else { json!([]) }}}})
    }

    fn songs_of(&self, context: &str) -> Vec<usize> {
        let n = number(context);
        match crate::model::split(context).0 {
            "album" => (n * SONGS..(n + 1) * SONGS).collect(),
            "artist" => (0..10).map(|i| n * SONGS * ALBUMS + i * 4).collect(),
            "track" => vec![n],
            _ if context == crate::model::DJ => (0..40).map(|i| if i % 5 == 4 { TALK } else { i * 23 % (9 * ALBUMS * SONGS) }).collect(),
            _ => self.playlists.iter().find(|p| context.ends_with(&p.0)).map(|p| p.2.clone()).unwrap_or_default(),
        }
    }

    fn answer(&mut self, method: &str, path: &str, query: &dyn Fn(&str) -> String, body: &Value, play: &Sender<(Vec<usize>, usize, String)>) -> (u16, Value) {
        let from: usize = query("offset").parse().unwrap_or(0);
        let limit: usize = query("limit").parse().unwrap_or(20);
        let page = |all: Vec<Value>| {
            let total = all.len();
            let items: Vec<Value> = all.into_iter().skip(from).take(limit).collect();
            let next = (from + items.len() < total).then_some("more");
            json!({"items": items, "total": total, "next": next, "offset": from})
        };
        let saved = |kind: &str| -> Vec<usize> { self.saved.iter().filter(|u| u.contains(kind)).map(|u| number(u)).collect() };
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let v = match (method, parts.as_slice()) {
            ("GET", ["me"]) => json!({"type": "user", "uri": "spotify:user:me", "id": "me", "display_name": "Demo Listener", "images": self.cover(777)}),
            ("GET", ["me", "tracks"]) => page(saved(":track:").iter().map(|n| json!({"track": self.track(*n)})).collect()),
            ("GET", ["me", "albums"]) => page(saved(":album:").iter().map(|n| json!({"album": self.album(*n)})).collect()),
            ("GET", ["me", "playlists"]) => page(self.playlists.iter().map(|p| self.playlist(&p.0)).collect()),
            ("POST", ["me", "playlists"]) => {
                let id = format!("demoplaylist{:09}", self.playlists.len() + 1);
                self.playlists.insert(0, (id.clone(), body["name"].as_str().unwrap_or("?").into(), vec![]));
                self.playlist(&id)
            }
            ("GET", ["me", "following"]) => json!({"artists": {"items": saved(":artist:").iter().map(|n| self.artist(*n)).collect::<Vec<_>>(), "total": 6, "cursors": {"after": null}}}),
            ("GET", ["me", "top", "tracks"]) => page((0..30).map(|i| self.track(i * 13)).collect()),
            ("GET", ["me", "top", "artists"]) => page((0..9).map(|i| self.artist(8 - i)).collect()),
            ("GET", ["me", "player", "recently-played"]) => page((0..50).map(|i| json!({"track": self.track((i * 31 + 4) % 400)})).collect()),
            ("GET", ["me", "player", "devices"]) => json!({"devices": [{"id": "phone", "name": "My phone"}, {"id": "demo-device", "name": "Tonearm"}]}),
            ("PUT", ["me", "player", "play"]) => {
                let context = body["context_uri"].as_str().unwrap_or("").to_owned();
                let songs = match body["uris"].as_array() {
                    Some(u) => u.iter().filter_map(Value::as_str).map(number).collect(),
                    None => self.songs_of(&context),
                };
                let start = body.pointer("/offset/uri").and_then(Value::as_str).map(number);
                let at = songs.iter().position(|s| Some(*s) == start).unwrap_or(0);
                let _ = play.send((songs, at, context));
                Value::Null
            }
            ("GET", ["me", "library", "contains"]) => query("uris").split(',').map(|u| json!(self.saved.iter().any(|s| s == u))).collect(),
            (_, ["me", "library"]) => {
                let u = query("uris");
                self.saved.retain(|s| *s != u);
                if method == "PUT" {
                    self.saved.insert(0, u);
                }
                Value::Null
            }
            ("GET", ["albums", id]) => {
                let mut a = self.album(number(id));
                a["tracks"] = page(self.songs_of(&uri("album", number(id))).iter().map(|n| self.track(*n)).collect());
                a
            }
            ("GET", ["tracks", id]) => self.track(number(id)),
            ("GET", ["artists", id]) => self.artist(number(id)),
            ("GET", ["artists", id, "albums"]) => {
                let group = query("include_groups");
                let all = (number(id) * ALBUMS..(number(id) + 1) * ALBUMS).map(|n| self.album(n));
                page(all.filter(|a| a["album_type"] == group.as_str()).collect())
            }
            ("GET", ["playlists", id]) if self.playlists.iter().any(|p| p.0 == *id) => self.playlist(id),
            ("GET", ["playlists", id, "items"]) => {
                if self.playlist(id)["owner"]["id"] != "me" {
                    return (403, json!({"error": {"status": 403, "message": "Forbidden"}}));
                }
                page(self.songs_of(id).iter().map(|n| json!({"item": self.track(*n)})).collect())
            }
            (_, ["playlists", id, "items"]) => {
                let Some(p) = self.playlists.iter_mut().find(|p| p.0 == *id) else { return (404, Value::Null) };
                if method == "POST" {
                    p.2.extend(body["uris"].as_array().into_iter().flatten().filter_map(Value::as_str).map(number));
                } else {
                    let gone: Vec<usize> = crate::model::list(body, "/items").iter().filter_map(|i| i["uri"].as_str()).map(number).collect();
                    p.2.retain(|s| !gone.contains(s));
                }
                json!({"snapshot_id": "x"})
            }
            ("GET", ["search"]) => {
                let words = query("q").to_lowercase();
                let by = words.strip_prefix("artist:").map(|w| w.trim_matches('"').to_owned());
                let has = |v: &Value| match &by {
                    Some(a) => v["artists"][0]["name"].as_str().unwrap_or("").to_lowercase() == *a,
                    None => v.to_string().to_lowercase().contains(&words),
                };
                let all = |kind: &str| -> Vec<Value> {
                    match kind {
                        "track" => (0..9 * ALBUMS * SONGS).map(|n| self.track(n)).filter(has).collect(),
                        "album" => (0..9 * ALBUMS).map(|n| self.album(n)).filter(has).collect(),
                        "artist" => (0..9).map(|n| self.artist(n)).filter(has).collect(),
                        _ => self.playlists.iter().map(|p| self.playlist(&p.0)).filter(has).collect(),
                    }
                };
                query("type").split(',').map(|kind| (format!("{kind}s"), page(all(kind)))).collect::<serde_json::Map<_, _>>().into()
            }
            // Two that really exist, for trying out the player, and some that do not.
            ("GET", ["youtube", "v3", "search"]) if query("q").contains("nothing") => json!({"items": []}),
            ("GET", ["youtube", "v3", "search"]) if query("q").contains("limit") => return (403, json!({"error": {"message": "x", "errors": [{"reason": "quotaExceeded"}]}})),
            ("GET", ["youtube", "v3", "search"]) => {
                let mut all: Vec<Value> = VIDEOS.iter().rev().map(|id| json!({"id": {"videoId": id}})).collect();
                all.push(json!({"id": {"playlistId": "PLdemo1"}, "snippet": self.site(1, "Rain &amp; Tea")["snippet"]}));
                all.push(json!({"id": {"channelId": "UCdemo2"}, "snippet": self.site(2, ARTISTS[2])["snippet"]}));
                json!({"items": all})
            }
            ("GET", ["youtube", "v3", "playlists"]) => json!({"items": (0..8).map(|i| self.site(i, PLAYLISTS[i % 7])).collect::<Vec<_>>()}),
            ("GET", ["youtube", "v3", "subscriptions"]) => json!({"items": (0..9).map(|i| self.site(i, ARTISTS[i])).collect::<Vec<_>>()}),
            ("GET", ["youtube", "v3", "channels"]) => json!({"items": [self.site(2, ARTISTS[2])]}),
            // In two parts.
            ("GET", ["youtube", "v3", "playlistItems"]) => {
                let second = query("pageToken") == "second";
                let ids = if second { &VIDEOS[5..] } else { &VIDEOS[..5] };
                let items: Vec<Value> = ids.iter().chain(&["gone"]).map(|id| json!({"contentDetails": {"videoId": id}})).collect();
                json!({"items": items, "nextPageToken": if second { Value::Null } else { json!("second") }, "pageInfo": {"totalResults": 12}})
            }
            ("GET", ["oembed"]) => {
                let url = query("url");
                let name = url.rsplit('/').next().unwrap_or("").replace('-', " ");
                json!({"title": format!("{name} by Demo"), "author_name": "Demo", "html": format!("tracks%2F{}", 9000 + url.len()), "thumbnail_url": format!("{}/cover/{}/300", self.base, 700 + url.len())})
            }
            ("GET", ["youtube", "v3", "videos"]) => {
                let ids = query("id");
                let ids: Vec<&str> = if ids.is_empty() { VIDEOS.to_vec() } else { ids.split(',').filter(|id| VIDEOS.contains(id)).collect() };
                let ids = ids.iter().map(|id| (VIDEOS.iter().position(|v| v == id).unwrap_or(0), id));
                let video = |(i, id): (usize, &&str)| json!({"id": id, "status": {"embeddable": true}, "contentDetails": {"duration": format!("PT{}M{}S", i + 2, i * 7)},
                    "snippet": {"title": format!("{} (Demo Video)", title(i * 11)), "channelTitle": ARTISTS[i % 9], "channelId": format!("UCdemo{}", i % 9), "thumbnails": {"medium": {"url": format!("{}/cover/{}/300", self.base, 300 + i)}}}});
                json!({"items": ids.map(video).collect::<Vec<_>>()})
            }
            // Lyrics, as LRCLIB sends them. Some songs are only found by searching, some not at all.
            ("GET", ["api", "get"]) if ["Paper", "Hollow"].iter().any(|w| query("track_name").starts_with(w)) => return (404, json!({"code": 404})),
            ("GET", ["api", "get"]) if query("track_name").starts_with("Silver") => json!({"instrumental": true}),
            ("GET", ["api", "get"]) => {
                let line = |i: usize| format!("[{:02}:{:02}.00]{}", i * 4 / 60, i * 4 % 60, if i % 9 == 8 { String::new() } else { format!("A made-up line about {}", title(i * 5)) });
                json!({"syncedLyrics": (1..40).map(line).collect::<Vec<_>>().join("\n")})
            }
            ("GET", ["api", "search"]) if query("track_name").starts_with("Hollow") => json!([]),
            ("GET", ["api", "search"]) => {
                let same = (0..9 * ALBUMS * SONGS).filter(|n| title(*n) == query("track_name"));
                let length = |n: usize| self.track(n)["duration_ms"].as_f64().unwrap_or(0.0) / 1000.0;
                same.map(|n| json!({"duration": length(n), "plainLyrics": "Words without times\nand a second line\n\nand the end"})).collect()
            }
            _ => return (404, json!({"error": {"status": 404, "message": "Not found"}})),
        };
        (200, v)
    }
}

/// A picture for an invented album: two colors and a few shapes.
fn picture(seed: usize, size: u32) -> Vec<u8> {
    let color = |n: usize| {
        let h = (n * 67 % 360) as f32 / 60.0;
        let part = |shift: f32| ((((h + shift) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0) * 190.0 + 40.0) as f32;
        [part(0.0), part(4.0), part(2.0)]
    };
    let (a, b, c) = (color(seed), color(seed * 3 + 2), color(seed * 5 + 1));
    let img = image::RgbImage::from_fn(size, size, |x, y| {
        let (u, v) = (x as f32 / size as f32, y as f32 / size as f32);
        let t = (u * (1 + seed % 3) as f32 + v) / (2 + seed % 3) as f32;
        let mut p = [0, 1, 2].map(|i| a[i] * (1.0 - t) + b[i] * t * 0.6);
        let (cx, cy, r) = (0.3 + (seed % 5) as f32 * 0.1, 0.35 + (seed % 4) as f32 * 0.1, 0.16 + (seed % 3) as f32 * 0.07);
        let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
        let inside = match seed % 3 {
            0 => d < r,
            1 => d < r * 1.5 && (d * 24.0) as i32 % 2 == 0,
            _ => (u - v + 0.1 * (seed % 4) as f32).abs() < r * 0.4,
        };
        if inside {
            p = [0, 1, 2].map(|i| c[i] * 0.6 + 100.0);
        }
        image::Rgb(p.map(|n| n as u8))
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).expect("a picture in memory");
    out.into_inner()
}

fn serve(mut stream: TcpStream, world: &Mutex<World>, play: &Sender<(Vec<usize>, usize, String)>) -> Option<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    let mut data = Vec::new();
    let mut part = [0u8; 4096];
    let (head, length) = loop {
        let n = stream.read(&mut part).ok().filter(|n| *n > 0)?;
        data.extend_from_slice(&part[..n]);
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..end]).into_owned();
            let length = head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:")?.trim().parse::<usize>().ok());
            data.drain(..end + 4);
            break (head, length.unwrap_or(0));
        }
    };
    while data.len() < length {
        let n = stream.read(&mut part).ok().filter(|n| *n > 0)?;
        data.extend_from_slice(&part[..n]);
    }
    let mut first = head.lines().next()?.split(' ');
    let (method, target) = (first.next()?, first.next()?);
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let field = |name: &str| query.split('&').filter_map(|f| f.split_once('=')).find(|f| f.0 == name).map_or(String::new(), |f| crate::api::decode(f.1));
    let (code, kind, body) = if let Some(rest) = path.strip_prefix("/cover/") {
        let (seed, size) = rest.split_once('/')?;
        (200, "image/jpeg", picture(seed.parse().ok()?, size.parse::<u32>().ok()?.min(640)))
    } else if path == "/api/token" {
        let form = String::from_utf8_lossy(&data).into_owned();
        world.lock().unwrap().log.push(format!("token {form}"));
        if form.contains("refresh_token=revoked") {
            (400, "application/json", br#"{"error":"invalid_grant"}"#.to_vec())
        } else {
            (200, "application/json", br#"{"access_token":"demo","expires_in":3600,"refresh_token":"demo-refresh"}"#.to_vec())
        }
    } else {
        let body = serde_json::from_slice(&data).unwrap_or_default();
        let mut w = world.lock().unwrap();
        w.log.push(format!("{method} {target}"));
        let (code, v) = w.answer(method, path, &field, &body, play);
        (code, "application/json", if v.is_null() { Vec::new() } else { v.to_string().into_bytes() })
    };
    write!(stream, "HTTP/1.1 {code} X\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).ok()?;
    stream.write_all(&body).ok()
}

/// A player that keeps time but makes no sound.
struct Deck {
    songs: Vec<usize>,
    at: usize,
    context: String,
    playing: bool,
    position: f64,
    since: Instant,
    volume: u64,
    shuffle: bool,
    context_repeat: bool,
    track_repeat: bool,
}

impl Deck {
    fn position(&self) -> f64 {
        self.position + if self.playing { self.since.elapsed().as_secs_f64() * 1000.0 } else { 0.0 }
    }

    fn go(&mut self, position: f64, playing: bool) {
        (self.position, self.since, self.playing) = (position, Instant::now(), playing);
    }

    fn step(&mut self, by: isize) {
        let n = self.songs.len().max(1) as isize;
        let to = self.at as isize + by;
        let end = to >= n && !self.context_repeat;
        self.at = to.rem_euclid(n) as usize;
        self.go(0.0, self.playing && !end);
    }

    fn state(&self, w: &World) -> Value {
        let name = w.playlists.iter().find(|p| self.context.ends_with(&p.0)).map_or("", |p| &p.1);
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_millis() as u64;
        json!({"type": "playback_state", "status": if self.songs.is_empty() { "idle" } else if self.playing { "playing" } else { "paused" },
            "audio_quality": {"tier": "lossless", "source_bit_depth": 24}, "item": self.songs.get(self.at).map(|n| w.entity(*n)),
            "context": {"uri": self.context, "decorations": {"identity": {"name": name}}},
            "position": {"position_ms": self.position() as u64, "timestamp_ms": now, "speed": if self.playing { 1.0 } else { 0.0 }},
            "volume": self.volume, "is_active": true, "options": {"shuffle": self.shuffle,
            "repeat": if self.track_repeat { "track" } else if self.context_repeat { "context" } else { "off" }}})
    }

    fn queue(&self, w: &World) -> Value {
        let next: Vec<Value> = self.songs.iter().skip(self.at + 1).take(50).map(|n| json!({"source": "context", "item": w.entity(*n)})).collect();
        json!({"type": "queue_changed", "previous": [], "upcoming": next})
    }
}

fn deck(stream: TcpStream, world: &Mutex<World>, play: &Receiver<(Vec<usize>, usize, String)>) -> Option<()> {
    let mut ws = tungstenite::accept(stream).ok()?;
    ws.get_ref().set_nonblocking(true).ok()?;
    let first = world.lock().unwrap().playlists[0].clone();
    let mut d = Deck {
        songs: first.2,
        at: 3,
        context: format!("spotify:playlist:{}", first.0),
        playing: true,
        position: 48_000.0,
        since: Instant::now(),
        volume: 40,
        shuffle: false,
        context_repeat: false,
        track_repeat: false,
    };
    ws.send(Message::text(json!({"type": "auth_state", "logged_in": true, "is_active": true, "device_name": "Tonearm"}).to_string())).ok()?;
    let mut news = true;
    loop {
        let length = d.songs.get(d.at).map(|n| world.lock().unwrap().track(*n)["duration_ms"].as_f64().unwrap_or(1e9));
        if d.playing && length.is_some_and(|l| d.position() >= l) {
            if d.track_repeat { d.go(0.0, true) } else { d.step(1) }
            news = true;
        }
        if news {
            news = false;
            let w = world.lock().unwrap();
            ws.send(Message::text(d.state(&w).to_string())).ok()?;
            ws.send(Message::text(d.queue(&w).to_string())).ok()?;
        }
        if let Ok((songs, at, context)) = play.recv_timeout(Duration::from_millis(15)) {
            (d.songs, d.at, d.context) = (songs, at, context);
            d.go(0.0, true);
            news = true;
        }
        let v: Value = match ws.read() {
            Ok(Message::Text(t)) => serde_json::from_str(&t).ok()?,
            Ok(Message::Close(_)) => return None,
            Ok(_) => continue,
            Err(WsError::Io(e)) if e.kind() == ErrorKind::WouldBlock => continue,
            Err(_) => return None,
        };
        news = true;
        let on = v["enabled"] == true;
        match v["command"].as_str()? {
            "play" => match v["uri"].as_str() {
                Some(u) => {
                    (d.songs, d.at, d.context) = (world.lock().unwrap().songs_of(u), 0, u.into());
                    d.go(0.0, true);
                }
                None => d.go(d.position(), true),
            },
            "pause" => d.go(d.position(), false),
            "skip_next" => d.step(1),
            "skip_prev" if d.position() > 3000.0 => d.go(0.0, d.playing),
            "skip_prev" => d.step(-1),
            "seek" => d.go(v["position_ms"].as_f64()?, d.playing),
            "set_volume" => d.volume = v["volume"].as_u64()?,
            "set_shuffle" => d.shuffle = on,
            "set_repeat_context" => d.context_repeat = on,
            "set_repeat_track" => d.track_repeat = on,
            "add_to_queue" => d.songs.insert(d.at + 1, number(v["uri"].as_str()?)),
            "get_queue" => {
                let w = world.lock().unwrap();
                ws.send(Message::text(d.queue(&w).to_string())).ok()?;
                news = false;
            }
            _ => news = false,
        }
    }
}

pub struct Demo {
    /// Address of the made-up Web API, login server and covers.
    pub base: String,
    pub player_port: u16,
    #[cfg_attr(not(test), allow(dead_code))]
    world: Arc<Mutex<World>>,
}

impl Demo {
    #[cfg(test)]
    pub fn log(&self) -> Vec<String> {
        self.world.lock().unwrap().log.clone()
    }
}

pub fn start() -> Demo {
    let http = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let player = TcpListener::bind("127.0.0.1:0").expect("a free port");
    let port = |l: &TcpListener| l.local_addr().expect("a bound port").port();
    let base = format!("http://127.0.0.1:{}", port(&http));
    let song = |i: usize| (i * 17 + 3) % (9 * ALBUMS * SONGS);
    let mut saved: Vec<String> = (0..260).map(|i| uri("track", song(i))).collect();
    saved.extend((0..14).map(|i| uri("album", i * 3)));
    saved.extend((0..6).map(|i| uri("artist", i)));
    let playlists = PLAYLISTS.iter().enumerate();
    let playlists = playlists.map(|(p, name)| (format!("demoplaylist{p:09}"), (*name).to_owned(), (0..30 + p * 40).map(|i| song(i * (p + 2) + p)).collect())).collect();
    let world = Arc::new(Mutex::new(World { base: base.clone(), saved, playlists, log: vec![] }));
    let demo = Demo { base, player_port: port(&player), world: world.clone() };
    let (tx, rx) = channel();
    let w = world.clone();
    std::thread::spawn(move || {
        for stream in http.incoming().flatten() {
            let (world, tx) = (w.clone(), tx.clone());
            std::thread::spawn(move || serve(stream, &world, &tx));
        }
    });
    std::thread::spawn(move || {
        for stream in player.incoming().flatten() {
            deck(stream, &world, &rx);
        }
    });
    demo
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_demo_addresses_look_like_spotifys() {
        assert_eq!(super::number(&super::uri("track", 123)), 123);
        assert_eq!(crate::model::split(&super::uri("album", 4)).0, "album");
        assert!(super::picture(3, 64).starts_with(&[0xFF, 0xD8]));
    }
}
