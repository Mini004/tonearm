//! Everything the user can change. It lives in one readable file, `data/settings.toml`, which can
//! also be edited by hand while the app runs. A theme is the `[look]` part in a file of its own.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
use std::path::Path;

/// A color, written as `"#8B7CFF"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hex(pub u32);

impl Serialize for Hex {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("#{:06X}", self.0 & 0xFF_FFFF))
    }
}

impl<'de> Deserialize<'de> for Hex {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let digits = s.trim().trim_start_matches('#');
        match u32::from_str_radix(digits, 16) {
            Ok(n) if digits.len() == 6 => Ok(Hex(n)),
            _ => Err(D::Error::custom(format!("\"{s}\" is not a color like \"#8B7CFF\""))),
        }
    }
}

/// A sidebar entry or player button. Hidden ones are written with a minus: `"-recents"`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Slot {
    pub id: String,
    pub show: bool,
}

impl Serialize for Slot {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{}{}", if self.show { "" } else { "-" }, self.id))
    }
}

impl<'de> Deserialize<'de> for Slot {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let id = s.trim_start_matches('-');
        Ok(Slot { id: id.to_owned(), show: id.len() == s.len() })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    /// The two background colors.
    Colors,
    /// The cover of the current song, blurred.
    Cover,
    /// A picture of the user's.
    Picture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Density {
    Compact,
    Normal,
    Roomy,
}

impl Density {
    pub fn scale(self) -> f32 {
        match self {
            Density::Compact => 0.8,
            Density::Normal => 1.0,
            Density::Roomy => 1.2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub name: String,
    pub dark: bool,
    pub accent: Hex,
    pub background: Hex,
    pub background_2: Hex,
    pub backdrop: Backdrop,
    /// Path of the picture, for `backdrop = "picture"`.
    pub picture: String,
    /// 0 is sharp, 1 is very soft.
    pub backdrop_blur: f32,
    /// How much the background color covers the cover or picture, 0 to 1.
    pub backdrop_dim: f32,
    /// How solid the panels are, 0 (clear glass) to 1.
    pub panels: f32,
    /// Font family. Empty is the Windows font.
    pub font: String,
    /// Size of the whole interface.
    pub size: f32,
    pub corners: f32,
    pub density: Density,
    /// Short, plain animations.
    pub calm: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            name: "Graphite".into(),
            dark: true,
            accent: Hex(0xB9A8FF),
            background: Hex(0x3A3842),
            background_2: Hex(0x1D1C22),
            backdrop: Backdrop::Cover,
            picture: String::new(),
            backdrop_blur: 0.8,
            backdrop_dim: 0.45,
            panels: 0.45,
            font: String::new(),
            size: 1.0,
            corners: 16.0,
            density: Density::Normal,
            calm: false,
        }
    }
}

impl Look {
    fn tidy(&mut self) {
        let unit = |v: &mut f32| *v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.5 };
        unit(&mut self.backdrop_blur);
        unit(&mut self.backdrop_dim);
        unit(&mut self.panels);
        self.size = if self.size.is_finite() { self.size.clamp(0.8, 1.4) } else { 1.0 };
        self.corners = if self.corners.is_finite() { self.corners.clamp(0.0, 30.0) } else { 16.0 };
    }
}

/// The themes that come with the app.
pub fn built_in() -> Vec<Look> {
    let look = |name: &str, dark, accent, background, background_2| Look {
        name: name.into(),
        dark,
        accent: Hex(accent),
        background: Hex(background),
        background_2: Hex(background_2),
        ..Look::default()
    };
    vec![
        Look::default(),
        look("Midnight", true, 0x5B8CFF, 0x16203A, 0x070A14),
        look("Aurora", true, 0x4FE3C1, 0x10403F, 0x1B1440),
        look("Rose", true, 0xFF7FA8, 0x4A2236, 0x1C0F18),
        look("Ember", true, 0xFF9A4D, 0x47241A, 0x160D0B),
        Look { backdrop: Backdrop::Colors, panels: 0.8, corners: 10.0, ..look("Black", true, 0xFFFFFF, 0x000000, 0x000000) },
        Look { backdrop_dim: 0.6, ..look("Daylight", false, 0x5B4BE0, 0xF3F1FA, 0xDDE6F5) },
        Look { backdrop: Backdrop::Colors, ..look("vyxx bois", true, 0xC45CFF, 0x5A189A, 0x10032B) },
    ]
}

pub const SIDEBAR: [&str; 8] = ["home", "search", "library", "liked", "recents", "queue", "youtube", "soundcloud"];
pub const CENTER: [&str; 5] = ["shuffle", "previous", "play", "next", "repeat"];
pub const RIGHT: [&str; 6] = ["quality", "volume", "dj", "lyrics", "queue", "expand"];

fn slots(ids: &[&str]) -> Vec<Slot> {
    ids.iter().map(|id| Slot { id: (*id).into(), show: true }).collect()
}

/// Keeps the user's order, drops what does not exist and adds what is missing after its usual neighbor.
fn tidy_slots(list: &mut Vec<Slot>, known: &[&str]) {
    let mut seen = Vec::new();
    list.retain(|s| {
        let keep = known.contains(&s.id.as_str()) && !seen.contains(&s.id);
        seen.push(s.id.clone());
        keep
    });
    for (i, id) in known.iter().enumerate() {
        if !list.iter().any(|s| s.id == *id) {
            let at = known[..i].last().and_then(|before| list.iter().position(|s| s.id == *before)).map_or(0, |p| p + 1);
            list.insert(at, Slot { id: (*id).into(), show: true });
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub sidebar_right: bool,
    pub sidebar_width: f32,
    pub sidebar: Vec<Slot>,
    /// The user's playlists, artists and albums under the sidebar entries.
    pub sidebar_saved: bool,
    pub player_top: bool,
    pub player_center: Vec<Slot>,
    pub player_right: Vec<Slot>,
    /// Page shown at the start, one of the sidebar entries.
    pub start: String,
    /// Width of a cover in the grids.
    pub covers: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Layout {
            sidebar_right: false,
            sidebar_width: 210.0,
            sidebar: slots(&SIDEBAR),
            sidebar_saved: true,
            player_top: false,
            player_center: slots(&CENTER),
            player_right: slots(&RIGHT),
            start: "home".into(),
            covers: 150.0,
        }
    }
}

impl Layout {
    fn tidy(&mut self) {
        tidy_slots(&mut self.sidebar, &SIDEBAR);
        tidy_slots(&mut self.player_center, &CENTER);
        tidy_slots(&mut self.player_right, &RIGHT);
        // The app is of no use without it.
        self.player_center.iter_mut().filter(|s| s.id == "play").for_each(|s| s.show = true);
        self.sidebar_width = if self.sidebar_width.is_finite() { self.sidebar_width.clamp(64.0, 360.0) } else { 210.0 };
        self.covers = if self.covers.is_finite() { self.covers.clamp(100.0, 260.0) } else { 150.0 };
        if !SIDEBAR.contains(&self.start.as_str()) {
            self.start = "home".into();
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Playback {
    pub volume: u8,
    /// Same loudness for every song: off, quiet, normal or loud.
    pub loudness: String,
    /// Name of this player in Spotify's device list.
    pub device: String,
    /// Take the sound card for itself: no other program can play sound meanwhile.
    pub exclusive: bool,
    pub media_keys: bool,
}

pub const LOUDNESS: [&str; 4] = ["off", "quiet", "normal", "loud"];

impl Default for Playback {
    fn default() -> Self {
        Playback { volume: 30, loudness: "normal".into(), device: "Tonearm".into(), exclusive: false, media_keys: true }
    }
}

/// What Tonearm does outside its window.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct System {
    /// Closing the window hides it, and the music goes on.
    pub stay: bool,
    pub auto_update: bool,
}

impl Default for System {
    fn default() -> Self {
        System { stay: true, auto_update: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Playlists, songs and artists on the SoundCloud page, like `forss/sets/soulhack`.
    pub soundcloud: Vec<String>,
    pub look: Look,
    pub layout: Layout,
    pub playback: Playback,
    pub system: System,
}

impl Settings {
    pub fn parse(text: &str) -> Result<Settings, String> {
        let mut s: Settings = toml::from_str(text).map_err(|e| e.to_string())?;
        s.look.tidy();
        s.layout.tidy();
        // They go into a script.
        s.soundcloud.retain(|p| p.split('/').all(crate::model::harmless));
        let p = &mut s.playback;
        p.volume = p.volume.min(100);
        if !LOUDNESS.contains(&p.loudness.as_str()) {
            p.loudness = "normal".into();
        }
        // It becomes an argument of the player.
        p.device = p.device.chars().filter(|c| !c.is_control()).take(40).collect::<String>().trim().trim_start_matches('-').to_owned();
        if p.device.is_empty() {
            p.device = "Tonearm".into();
        }
        Ok(s)
    }

    /// The saved settings. A file with a mistake is kept as `settings.broken.toml`.
    pub fn load(file: &Path) -> (Settings, Option<String>) {
        let Ok(text) = std::fs::read_to_string(file) else { return (Settings::default(), None) };
        match Settings::parse(&text) {
            Ok(s) => (s, None),
            Err(e) => {
                let _ = std::fs::copy(file, file.with_extension("broken.toml"));
                (Settings::default(), Some(e))
            }
        }
    }

    pub fn save(&self, file: &Path) -> std::io::Result<()> {
        write(file, &toml::to_string_pretty(self).map_err(std::io::Error::other)?)
    }
}

/// Replaces a file in one step, so a crash never leaves half of it.
pub fn write(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let part = file.with_extension("part");
    std::fs::write(&part, text)?;
    std::fs::rename(part, file)
}

pub fn read_look(file: &Path) -> Result<Look, String> {
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let mut look: Look = toml::from_str(&text).map_err(|e| e.to_string())?;
    look.tidy();
    Ok(look)
}

/// Saves a theme as `NAME.toml` in `dir` and returns the file name used.
pub fn write_look(dir: &Path, look: &Look) -> std::io::Result<String> {
    let name: String = look.name.chars().map(|c| if c.is_alphanumeric() || " -_".contains(c) { c } else { '_' }).collect();
    let name = format!("{}.toml", if name.trim().is_empty() { "My theme" } else { name.trim() });
    write(&dir.join(&name), &toml::to_string_pretty(look).map_err(std::io::Error::other)?)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_file_reads_back_the_same() {
        let dir = std::env::temp_dir().join(format!("tonearm-{}", std::process::id()));
        let file = dir.join("settings.toml");
        let mut s = Settings::default();
        s.look = built_in().remove(6);
        s.look.picture = r"C:\Bilder\Größe \ test.png".into();
        s.layout.sidebar.swap(0, 3);
        s.layout.sidebar[1].show = false;
        s.playback.volume = 77;
        s.save(&file).unwrap();
        assert_eq!(Settings::load(&file), (s.clone(), None));
        assert!(std::fs::read_to_string(&file).unwrap().contains("\"-search\""));

        std::fs::write(&file, "[look]\naccent = \"red\"").unwrap();
        let (back, error) = Settings::load(&file);
        assert_eq!(back, Settings::default());
        assert!(error.unwrap().contains("not a color"));
        assert!(dir.join("settings.broken.toml").exists());

        let name = write_look(&dir, &Look { name: "a/b: ..".into(), ..s.look.clone() }).unwrap();
        assert_eq!(name, "a_b_ __.toml");
        assert_eq!(read_look(&dir.join(name)).unwrap().accent, s.look.accent);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_with_odd_values_is_made_usable() {
        let s = Settings::parse(
            "[look]\ncorners = 900\nsize = nan\n[layout]\nsidebar = [\"queue\", \"-home\", \"nonsense\", \"queue\"]\nplayer_center = [\"-play\"]\nstart = \"x\"\n[playback]\nvolume = 250\ndevice = \"--api-key\"",
        )
        .unwrap();
        assert_eq!((s.look.corners, s.look.size), (30.0, 1.0));
        let ids: Vec<_> = s.layout.sidebar.iter().map(|s| (s.id.as_str(), s.show)).collect();
        // Entries that are newer than the file follow their usual neighbor.
        assert_eq!(ids[..4], [("queue", true), ("youtube", true), ("soundcloud", true), ("home", false)]);
        assert_eq!(ids.len(), SIDEBAR.len());
        assert!(s.layout.player_center.iter().any(|s| s.id == "play" && s.show));
        // A button that is newer than the file.
        let s2 = Settings::parse("[layout]\nplayer_right = [\"expand\", \"-volume\", \"queue\", \"quality\"]").unwrap();
        assert_eq!(s2.layout.player_right.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["expand", "volume", "dj", "lyrics", "queue", "quality"]);
        assert_eq!((s.layout.start.as_str(), s.playback.volume, s.playback.device.as_str()), ("home", 100, "api-key"));
        assert_eq!(Settings::parse("").unwrap(), Settings::default());
    }
}
