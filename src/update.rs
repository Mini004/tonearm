//! Looks for new versions: of Spotify's player on Spotify's server, and of Tonearm itself on GitHub.
//! Tonearm is also new when its program file has been replaced by hand.

use crate::model::{list, text};
use crate::{Msg, Outbox, api, player};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Debug, PartialEq)]
pub enum News {
    Current,
    Checking,
    /// A new player is downloaded and is used from its next start.
    Player,
    /// Tonearm's program file is a new one.
    App,
    Failed(String),
}

/// Look without being asked.
pub static AUTO: AtomicBool = AtomicBool::new(false);

/// Spotify has a new build almost every day, and one lasts 90 days.
const OLD: Duration = Duration::from_secs(14 * 24 * 3600);
const EVERY: Duration = Duration::from_secs(6 * 3600);

/// The newest Tonearm, put there by `release.py`.
const RELEASE: &str = "https://api.github.com/repos/Mini004/tonearm/releases/latest";

/// `soloist` is the player's folder. Send something to look at once.
pub fn start(soloist: PathBuf, out: Outbox) -> Sender<()> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let exe = std::env::current_exe().unwrap_or_default();
        let ours = stamp(&exe);
        let mut before = ours;
        let mut looked: Option<Instant> = None;
        loop {
            let asked = match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(()) => true,
                Err(RecvTimeoutError::Timeout) => false,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            // The one this version has replaced.
            let _ = std::fs::remove_file(exe.with_file_name("Tonearm-old.exe"));
            // Not while it is still being copied.
            let now = stamp(&exe);
            let mut app = now.is_some() && now != ours && now == before;
            before = now;
            let mut failed = None;
            if asked || AUTO.load(Relaxed) && looked.is_none_or(|l| l.elapsed() > EVERY) {
                looked = Some(Instant::now());
                if asked {
                    out.send(Msg::Update(News::Checking));
                }
                failed = look(&soloist, asked).err();
                // Not while a new one already waits for the restart.
                if now == ours {
                    match renew(RELEASE, env!("CARGO_PKG_VERSION"), &exe) {
                        Ok(new) => app = new,
                        Err(e) => failed = Some(e),
                    }
                }
                failed = failed.filter(|_| asked);
            }
            // Repeated until it is used, because the app waits for a quiet moment.
            if app {
                out.send(Msg::Update(News::App));
            } else if player::waiting(&soloist) {
                out.send(Msg::Update(News::Player));
            } else if let Some(e) = failed {
                out.send(Msg::Update(News::Failed(e)));
            } else if asked {
                out.send(Msg::Update(News::Current));
            }
        }
    });
    tx
}

fn stamp(exe: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(exe).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// `v0.10.1` as numbers, so that it is newer than 0.9.0. Anything else is older than every version.
fn number(version: &str) -> Option<[u32; 3]> {
    let parts: Option<Vec<u32>> = version.trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect();
    parts?.try_into().ok()
}

/// Puts a newer Tonearm, if there is one, in place of the program file `exe`. It is used from the next start.
fn renew(release: &str, ours: &str, exe: &Path) -> Result<bool, String> {
    let mut answer = api::agent().get(release).call().map_err(|e| e.to_string())?;
    if !answer.status().is_success() {
        return Err(format!("GitHub answered {}", answer.status()));
    }
    let v: Value = answer.body_mut().read_json().map_err(|e| e.to_string())?;
    if number(text(&v, "/tag_name")) <= number(ours) {
        return Ok(false);
    }
    let file = list(&v, "/assets").iter().find(|a| a["name"] == "Tonearm.zip").ok_or("the new version has no Tonearm.zip")?;
    let request = api::agent().get(text(file, "/browser_download_url")).config().timeout_global(Some(Duration::from_secs(900))).build();
    let mut answer = request.call().map_err(|e| e.to_string())?;
    let zip = answer.body_mut().with_config().limit(200_000_000).read_to_vec().map_err(|e| e.to_string())?;
    let sum: String = Sha256::digest(&zip).iter().map(|b| format!("{b:02x}")).collect();
    if text(file, "/digest") != format!("sha256:{sum}") {
        return Err("the download is damaged".into());
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip)).map_err(|e| e.to_string())?;
    let mut data = Vec::new();
    archive.by_name("Tonearm/Tonearm.exe").map_err(|e| e.to_string())?.read_to_end(&mut data).map_err(|e| e.to_string())?;
    // A running program cannot be overwritten, but it can be renamed.
    let (new, old) = (exe.with_file_name("Tonearm-new.exe"), exe.with_file_name("Tonearm-old.exe"));
    std::fs::write(&new, data).and_then(|()| std::fs::rename(exe, &old)).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(&new, exe) {
        let _ = std::fs::rename(old, exe);
        return Err(e.to_string());
    }
    Ok(true)
}

/// Downloads a newer player, to be used from its next start.
fn look(soloist: &Path, asked: bool) -> Result<(), String> {
    let Some((version, age)) = player::installed(soloist) else { return Ok(()) };
    if player::waiting(soloist) || !asked && age < OLD {
        return Ok(());
    }
    if !version.is_empty() && player::latest()? == version {
        return Ok(());
    }
    let (zip, version) = player::fetch(|_| {})?;
    player::stage(&zip, &version, soloist)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn only_a_newer_and_whole_tonearm_replaces_this_one() {
        assert!(number("v0.10.0") > number("0.9.9") && number("v1.0.0") > number("0.99.0"));
        assert!(number("v0.9.0") <= number("0.9.0") && number("nightly") < number("0.0.1") && number("v1.2") == None);

        let mut z = zip::ZipWriter::new(std::io::Cursor::new(vec![]));
        z.start_file("Tonearm/Tonearm.exe", zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(b"new").unwrap();
        let zip = z.finish().unwrap().into_inner();
        let sum: String = Sha256::digest(&zip).iter().map(|b| format!("{b:02x}")).collect();

        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", server.local_addr().unwrap());
        let release = |digest: &str| json!({"tag_name": "v0.10.0", "assets": [
            {"name": "Tonearm.zip", "digest": format!("sha256:{digest}"), "browser_download_url": format!("{base}/zip")}]});
        let (good, bad) = (release(&sum).to_string(), release("00").to_string());
        std::thread::spawn(move || {
            for s in server.incoming() {
                let mut s = s.unwrap();
                let mut part = [0; 2048];
                let n = s.read(&mut part).unwrap();
                let (state, body) = match String::from_utf8_lossy(&part[..n]).split(' ').nth(1) {
                    Some("/zip") => ("200 OK", zip.as_slice()),
                    Some("/good") => ("200 OK", good.as_bytes()),
                    Some("/bad") => ("200 OK", bad.as_bytes()),
                    _ => ("404 Not Found", &b"{}"[..]),
                };
                let head = format!("HTTP/1.1 {state}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                s.write_all(&[head.as_bytes(), body].concat()).unwrap();
            }
        });

        let dir = std::env::temp_dir().join(format!("tonearm-update-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("Tonearm.exe");
        std::fs::write(&exe, "old").unwrap();
        let has = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
        assert_eq!(renew(&format!("{base}/good"), "0.10.0", &exe), Ok(false));
        assert!(renew(&format!("{base}/bad"), "0.9.0", &exe).unwrap_err().contains("damaged"));
        assert!(renew(&format!("{base}/none"), "0.9.0", &exe).is_err());
        assert_eq!((has("Tonearm.exe").as_str(), has("Tonearm-old.exe").as_str()), ("old", ""));
        assert_eq!(renew(&format!("{base}/good"), "0.9.0", &exe), Ok(true));
        assert_eq!((has("Tonearm.exe").as_str(), has("Tonearm-old.exe").as_str(), has("Tonearm-new.exe").as_str()), ("new", "old", ""));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
