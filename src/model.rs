//! Songs, albums, artists and playlists, read from Spotify's answers. Two shapes exist: the Web
//! API's and the player's ("entity").

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Something with a name and a Spotify address.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub name: String,
    pub uri: String,
}

/// A cover in the sizes Spotify offers, smallest first: (width, address).
pub type Cover = Vec<(u32, String)>;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    pub uri: String,
    pub name: String,
    pub artists: Vec<Link>,
    pub album: Link,
    pub cover: Cover,
    pub ms: u32,
    pub explicit: bool,
    /// When it got its heart, in seconds since 1970. Only known in Liked Songs.
    pub added: u64,
}

/// An album, artist or playlist.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Card {
    pub uri: String,
    pub name: String,
    pub sub: String,
    pub cover: Cover,
    /// Songs in it, if known.
    pub total: u32,
    /// A playlist of the user's own, which can be changed.
    pub mine: bool,
    /// For the user to open on Spotify.
    pub about: String,
}

pub fn text<'a>(v: &'a Value, path: &str) -> &'a str {
    v.pointer(path).and_then(Value::as_str).unwrap_or("")
}

fn number(v: &Value, path: &str) -> u32 {
    v.pointer(path).and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, u32::MAX as f64) as u32
}

pub fn list<'a>(v: &'a Value, path: &str) -> &'a [Value] {
    v.pointer(path).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

/// `spotify:album:XYZ` is ("album", "XYZ").
pub fn split(uri: &str) -> (&str, &str) {
    let mut parts = uri.rsplitn(3, ':');
    let id = parts.next().unwrap_or("");
    (parts.next().unwrap_or(""), id)
}

pub fn page_address(uri: &str) -> String {
    let (kind, id) = split(uri);
    match (uri.split(':').next(), kind) {
        (Some("youtube"), "video") => format!("https://www.youtube.com/watch?v={id}"),
        (Some("youtube"), "mix") => format!("https://www.youtube.com/watch?v={id}&list=RD{id}"),
        (Some("youtube"), "playlist") => format!("https://www.youtube.com/playlist?list={id}"),
        (Some("youtube"), _) if id.starts_with('@') => format!("https://www.youtube.com/{id}"),
        (Some("youtube"), _) => format!("https://www.youtube.com/channel/{id}"),
        (Some("soundcloud"), _) => format!("https://soundcloud.com/{id}"),
        _ => format!("https://open.spotify.com/{kind}/{id}"),
    }
}

/// Understands an address copied from Spotify, `https://open.spotify.com/album/XYZ?si=…`, or a URI,
/// and those of YouTube and SoundCloud.
pub fn from_address(s: &str) -> Option<String> {
    let s = s.trim();
    from_spotify(s).or_else(|| from_elsewhere(s))
}

/// Parts of an address that may go into a script or another address.
pub fn harmless(s: &str) -> bool {
    (1..100).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn from_elsewhere(s: &str) -> Option<String> {
    let s = s.strip_prefix("https://").or(s.strip_prefix("http://")).unwrap_or(s);
    let (host, rest) = s.split('#').next()?.split_once('/')?;
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let field = |name: &str| query.split('&').filter_map(|f| f.split_once('=')).find(|f| f.0 == name).map(|f| f.1).filter(|v| harmless(v));
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let good = parts.iter().all(|p| harmless(p));
    // One video goes on with YouTube's mix for it.
    let mix = |id: &str| Some(format!("youtube:mix:{id}"));
    match (["www.", "m.", "music."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(host), parts.as_slice()) {
        ("youtube.com", ["watch" | "playlist"]) => match (field("list"), field("v")) {
            (Some(list), None) => Some(format!("youtube:playlist:{list}")),
            (Some(list), _) if !list.starts_with("RD") => Some(format!("youtube:playlist:{list}")),
            (_, v) => mix(v?),
        },
        ("youtube.com", ["shorts" | "live" | "embed", id]) | ("youtu.be", [id]) if good => mix(id),
        ("youtube.com", ["channel", id]) if good => Some(format!("youtube:channel:{id}")),
        ("youtube.com", [name, ..]) if name.strip_prefix('@').is_some_and(|n| harmless(&n.replace('.', ""))) => Some(format!("youtube:channel:{name}")),
        ("on.soundcloud.com", [code]) if good => Some(format!("soundcloud:short:{code}")),
        ("soundcloud.com", ["you" | "discover" | "search" | "feed" | "stream" | "upload" | "charts", ..]) => None,
        ("soundcloud.com", p) if good && p.len() < 5 => Some(sound_address(&p.join("/"))),
        _ => None,
    }
}

/// `forss/sets/soulhack`, a page of SoundCloud, as an address of ours.
pub fn sound_address(path: &str) -> String {
    let kind = if path.contains("/sets/") { "set" } else if path.contains('/') { "song" } else { "artist" };
    format!("soundcloud:{kind}:{path}")
}

fn from_spotify(s: &str) -> Option<String> {
    let rest = match s.strip_prefix("spotify:") {
        Some(rest) => rest.replace(':', "/"),
        None => s.strip_prefix("https://open.spotify.com/")?.split(['?', '#']).next()?.to_owned(),
    };
    let mut parts = rest.trim_end_matches('/').rsplit('/');
    let (id, kind) = (parts.next()?, parts.next()?);
    let good = ["track", "album", "artist", "playlist"].contains(&kind)
        && (10..40).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric());
    good.then(|| format!("spotify:{kind}:{id}"))
}

fn web_cover(v: &Value) -> Cover {
    let mut c: Cover = list(v, "/images")
        .iter()
        .filter(|i| !text(i, "/url").is_empty())
        // Playlists made by hand have one picture without a size.
        .map(|i| (match number(i, "/width") { 0 => 640, n => n }, text(i, "/url").to_owned()))
        .collect();
    c.sort();
    c
}

fn links(v: &Value, path: &str) -> Vec<Link> {
    let link = |a: &Value| Link { name: text(a, "/name").into(), uri: text(a, "/uri").into() };
    list(v, path).iter().map(link).filter(|l| !l.name.is_empty()).collect()
}

pub fn names(list: &[Link]) -> String {
    list.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ")
}

impl Track {
    pub fn web(v: &Value) -> Option<Track> {
        let uri = text(v, "/uri");
        let episode = text(v, "/type") == "episode";
        if uri.is_empty() {
            return None;
        }
        let (parent, artists) = if episode {
            let show = Link { name: text(v, "/show/name").into(), uri: text(v, "/show/uri").into() };
            (Value::Null, vec![show])
        } else {
            (v.pointer("/album").cloned().unwrap_or_default(), links(v, "/artists"))
        };
        Some(Track {
            uri: uri.into(),
            name: text(v, "/name").into(),
            artists,
            album: Link { name: text(&parent, "/name").into(), uri: text(&parent, "/uri").into() },
            cover: web_cover(if episode { v } else { &parent }),
            ms: number(v, "/duration_ms"),
            explicit: v["explicit"] == true,
            added: 0,
        })
    }

    pub fn entity(v: &Value) -> Option<Track> {
        let uri = text(v, "/uri");
        if uri.is_empty() {
            return None;
        }
        let one = |e: &Value| Link { name: text(e, "/decorations/identity/name").into(), uri: text(e, "/uri").into() };
        let parent = v.pointer("/decorations/parent/entity").cloned().unwrap_or_default();
        Some(Track {
            uri: uri.into(),
            name: if is_talk(uri) { "DJ".into() } else { one(v).name },
            artists: list(v, "/decorations/creators").iter().map(|c| one(&c["entity"])).filter(|l| !l.name.is_empty()).collect(),
            album: one(&parent),
            cover: match entity_cover(v) {
                c if c.is_empty() => entity_cover(&parent),
                c => c,
            },
            ms: number(v, "/decorations/playback/duration_ms"),
            explicit: list(v, "/decorations/playback/content_ratings").iter().any(|r| r == "explicit"),
            added: 0,
        })
    }
}

fn entity_cover(v: &Value) -> Cover {
    let width = |s: &str| match s {
        "small" => 64,
        "default" => 300,
        "large" => 640,
        "xlarge" => 1000,
        _ => 300,
    };
    let mut c: Cover = list(v, "/decorations/visual_identity/cover")
        .iter()
        .filter(|i| !text(i, "/url").is_empty())
        .map(|i| (width(text(i, "/size")), text(i, "/url").to_owned()))
        .collect();
    c.sort();
    c
}

/// Spotify's AI DJ, the same address for everyone.
pub const DJ: &str = "spotify:playlist:37i9dQZF1EYkqdzj48dyYq";

/// The DJ talking between two blocks of songs. The player lists that like a song.
pub fn is_talk(uri: &str) -> bool {
    uri.starts_with("spotify:media:")
}

impl Card {
    /// `me` is the user's own id, to tell which playlists are theirs.
    pub fn web(v: &Value, me: &str) -> Option<Card> {
        let uri = text(v, "/uri");
        if uri.is_empty() {
            return None;
        }
        let year = text(v, "/release_date").get(..4).unwrap_or("");
        let artists = names(&links(v, "/artists"));
        let kind = match text(v, "/album_type") {
            "single" => "Single",
            "compilation" => "Compilation",
            _ => "Album",
        };
        let (sub, about) = match text(v, "/type") {
            "artist" => ("Artist".to_owned(), String::new()),
            "playlist" => (format!("By {}", text(v, "/owner/display_name")), plain(text(v, "/description"))),
            _ => (artists, [kind, year].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ")),
        };
        Some(Card {
            uri: uri.into(),
            name: text(v, "/name").into(),
            sub,
            cover: web_cover(v),
            total: number(v, "/total_tracks").max(number(v, "/items/total")).max(number(v, "/tracks/total")),
            mine: !me.is_empty() && text(v, "/type") == "playlist" && (text(v, "/owner/id") == me || v["collaborative"] == true),
            about,
        })
    }

    pub fn round(&self) -> bool {
        ["artist", "channel"].contains(&split(&self.uri).0)
    }
}

/// The seconds since 1970 of a time like `2026-12-26T17:29:40Z`, or 0.
pub fn seconds(time: &str) -> u64 {
    let n: Vec<u64> = time.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect();
    let &[y, m, d, h, min, s, ..] = n.as_slice() else { return 0 };
    if !(1970..3000).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 {
        return 0;
    }
    // Years that begin in March have the leap day at their end.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d - 1;
    (days - 719_468) * 86_400 + h * 3600 + min * 60 + s
}

/// Playlist descriptions contain links and HTML escapes.
pub fn plain(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        match c {
            '<' => tag = true,
            '>' if tag => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    for (from, to) in [("&quot;", "\""), ("&#x27;", "'"), ("&#39;", "'"), ("&#x2F;", "/"), ("&lt;", "<"), ("&gt;", ">"), ("&amp;", "&")] {
        out = out.replace(from, to);
    }
    out
}

/// The address of the smallest picture that is at least `px` wide.
pub fn pick(cover: &Cover, px: u32) -> Option<&str> {
    cover.iter().find(|c| c.0 >= px).or(cover.last()).map(|c| c.1.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn songs_are_read_from_both_shapes() {
        let web = json!({"uri":"spotify:track:t1","type":"track","name":"One","duration_ms":61000,"explicit":true,
            "artists":[{"name":"A","uri":"spotify:artist:a"},{"name":"B","uri":"spotify:artist:b"}],
            "album":{"name":"Al","uri":"spotify:album:al","images":[{"url":"big","width":640},{"url":"small","width":64}]}});
        let player = json!({"uri":"spotify:track:t1","entity_type":"track","decorations":{"identity":{"name":"One"},
            "visual_identity":{"cover":[{"url":"big","size":"large"},{"url":"small","size":"small"}]},
            "parent":{"entity":{"uri":"spotify:album:al","decorations":{"identity":{"name":"Al"}}}},
            "creators":[{"entity":{"uri":"spotify:artist:a","decorations":{"identity":{"name":"A"}}}},{"entity":{"uri":"spotify:artist:b","decorations":{"identity":{"name":"B"}}}}],
            "playback":{"duration_ms":61000,"content_ratings":["explicit"]}}});
        let t = Track::web(&web).unwrap();
        assert_eq!(t, Track::entity(&player).unwrap());
        assert_eq!(names(&t.artists), "A, B");
        assert_eq!((pick(&t.cover, 50), pick(&t.cover, 65), pick(&t.cover, 2000)), (Some("small"), Some("big"), Some("big")));
        // Removed songs and an idle player.
        assert_eq!(Track::web(&Value::Null), None);
        assert_eq!(Track::entity(&json!({"uri":"","decorations":{}})), None);
    }

    #[test]
    fn cards_and_addresses() {
        let p = json!({"uri":"spotify:playlist:p","type":"playlist","name":"Mix","description":"a &amp; <a href=x>b</a>",
            "owner":{"id":"me","display_name":"Me"},"images":[{"url":"u","width":null}],"items":{"total":7}});
        let c = Card::web(&p, "me").unwrap();
        assert_eq!((c.total, c.mine, c.about.as_str(), c.sub.as_str(), c.cover[0].0), (7, true, "a & b", "By Me", 640));
        assert!(!Card::web(&p, "").unwrap().mine);
        let id = "4aawyAB9vmqN3uQ7FjRGTy";
        let uri = Some(format!("spotify:album:{id}"));
        assert_eq!(from_address(&format!("https://open.spotify.com/intl-de/album/{id}?si=1")), uri);
        assert_eq!(from_address(&format!(" spotify:album:{id} ")), uri);
        assert_eq!(from_address("https://example.com/album/4aawyAB9vmqN3uQ7FjRGTy"), None);
        assert_eq!(from_address("some words"), None);
        let times = ["1970-01-01T00:00:00Z", "2000-02-29T12:00:00Z", "2026-12-26T17:29:40Z", "2026-13-01T00:00:00Z", ""];
        assert_eq!(times.map(seconds), [0, 951_825_600, 1_798_306_180, 0, 0]);
        for (address, uri) in [
            ("https://www.youtube.com/watch?v=aqz-KE-bpKQ&t=3", "youtube:mix:aqz-KE-bpKQ"),
            ("https://youtu.be/aqz-KE-bpKQ?si=x", "youtube:mix:aqz-KE-bpKQ"),
            ("https://music.youtube.com/watch?v=aqz-KE-bpKQ&list=RDAMVMaqz-KE-bpKQ", "youtube:mix:aqz-KE-bpKQ"),
            ("https://www.youtube.com/watch?v=aqz-KE-bpKQ&list=PLabc", "youtube:playlist:PLabc"),
            ("youtube.com/playlist?list=PLabc", "youtube:playlist:PLabc"),
            ("https://www.youtube.com/@some.one/videos", "youtube:channel:@some.one"),
            ("https://soundcloud.com/forss/sets/soulhack?si=1", "soundcloud:set:forss/sets/soulhack"),
            ("https://soundcloud.com/forss/flickermood", "soundcloud:song:forss/flickermood"),
            ("https://m.soundcloud.com/forss/", "soundcloud:artist:forss"),
            ("https://on.soundcloud.com/AbC", "soundcloud:short:AbC"),
        ] {
            assert_eq!(from_address(address).as_deref(), Some(uri), "{address}");
        }
        assert_eq!(from_address("https://youtu.be/x');alert('"), None);
        assert_eq!(from_address("https://soundcloud.com/a/b'c"), None);
        assert_eq!(from_address("https://soundcloud.com/discover"), None);
        assert_eq!(page_address("soundcloud:set:forss/sets/soulhack"), "https://soundcloud.com/forss/sets/soulhack");
        assert_eq!(page_address(&uri.unwrap()), format!("https://open.spotify.com/album/{id}"));
    }
}
