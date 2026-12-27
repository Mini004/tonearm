# Tonearm

A desktop player for Spotify Premium on Windows, written in Rust. Glass look, themes, and a layout you can
rearrange. It also plays YouTube and SoundCloud. For personal use. Not made or supported by Spotify, YouTube or
SoundCloud.

## Start

1. Download [Tonearm.zip](https://github.com/Mini004/tonearm/releases/latest/download/Tonearm.zip) and unpack it into a
   folder of its own, not into `Program Files`.
2. Open `Tonearm\Tonearm.exe`. Windows may warn about an unknown app, because the program is not signed.
3. Follow the steps in the window. Tonearm updates itself from then on.

You need Windows 10 or 11 (64 bit) and Spotify Premium. Never send anyone the folder `data`: your logins are in it.

Everything Tonearm keeps is in `Tonearm\data`: `settings.toml`, `themes\`, `fonts\`
(put font files there), the encrypted login, covers, and Spotify's player.

`Tonearm.exe --demo` shows the app with made-up music and no account.

## Connect Spotify (once)

You need Spotify Premium. The app shows the same steps under Settings, "Connect Spotify…".

1. Open <https://developer.spotify.com/dashboard>, log in, press "Create app". Any name. Redirect URI:
   `http://127.0.0.1:8898/callback`. Save.
2. Copy the app's Client ID into Tonearm and press "Log in". Allow the access in the browser.
3. Read Spotify's terms, tick the box, press "Download the player". This is Spotify Soloist, from Spotify's
   server.
4. Open <https://developer.spotify.com/dashboard/soloist>, generate a key, paste it into Tonearm. Treat it like
   a password.
5. In the Spotify app on your phone (same Wi-Fi) or on this PC: play something, open the devices list, pick
   "Tonearm".

## The icon beside the clock

A click on it opens a small player: song, time, volume, heart, DJ, Liked Songs, a sleep timer, and Settings, Restart
and Quit. A double click opens the window. Switches there and under Settings, "Tray and updates":

- Keep playing when closed (on): closing the window only hides it. Quit ends Tonearm.
- Start with Windows (off): starts hidden, in the tray.
- Update by itself (on): every six hours Tonearm looks for a new version on this page's releases, and downloads it if
  its checksum is right. Spotify's player works for about 90 days, so a newer one is downloaded when it is two weeks old.
  Both are used after the next restart. Tonearm restarts by itself only while its window is hidden and no music has played
  for a minute; before that there is a Restart button here.

## Make it yours

- Settings, Look: themes, accent and background colors, song cover or your own picture behind everything, blur,
  how solid the panels are, corners, font, row height, size of everything. "Save theme" writes one small file you can
  share. Drop a picture or a theme file on the window to use it.
- Settings, Layout: sidebar left or right, player at the top or bottom, size of covers, start page. Drag sidebar
  entries and player buttons into another order, or switch them off.
- The DJ button in the player starts Spotify's DJ. While it plays, the button skips to where the DJ talks next.
- The Lyrics button shows the words of the song. Timed lines follow the music; a click on one goes there. They come from
  <https://lrclib.net>, a free collection, which is sent the name, artist and length of a song while its lyrics are open.
  Found lyrics are kept in `data\lyrics`.
- YouTube in the sidebar has Tonearm's own search and lists: mixes, your playlists, channels and liked videos. The
  search needs a free key from Google (100 searches a day), your own lists a login on top; the page shows how to get both.
  They are kept encrypted in `data\youtube.bin` and `data\google.bin`, and Tonearm may only read. "Mix from this" on a
  video, or a pasted link to one, plays it and goes on with YouTube's mix for it. The "My Mix" lists of YouTube's own
  start page are not open to other apps.
  Picture and sound come from YouTube's embedded player. Its rules want the video to be seen while it plays: it is in the
  corner, large with the button at the right end of the player, and pauses when the window is closed to the tray. Three
  buttons beside that one choose another place: the whole screen, the whole window above the player (Esc leaves both), or
  a small window of its own that stays above all others. In that one it goes on when Tonearm is closed to the tray; Space
  pauses it, and closing it brings the video back.
- SoundCloud in the sidebar has its charts, and takes links to playlists, songs and profiles, or an artist's name as it is
  in the link. A heart keeps a list on that page. It needs no key and plays through SoundCloud's own embedded player, which
  is not shown. There is no search: SoundCloud only gives that to apps of people with its paid Artist Pro plan.
- The search on the start and search pages looks on Spotify, YouTube and SoundCloud. The last 12 searches stay on the
  search page for 30 days, each with songs from all three (`data\searches.json`). YouTube is asked after a pause in
  typing or with Enter, because of its 100 searches a day. SoundCloud has no search for apps, so Tonearm tries the words
  as names of artists and songs, and looks through the songs it has already seen there.
- Liked Songs has the songs of all three in one list, by the time of their hearts, and plays them one after the other.
  Spotify only takes its own songs, so the others are kept in `data\liked.json` on this PC and are not in Spotify's app.
  With the window closed to the tray, videos from YouTube are left out, because they have to be seen, unless they are in
  their own window.
- Only one of Spotify, YouTube and SoundCloud plays at a time. Space, Ctrl+Left/Right, the queue and the media keys go to
  the one heard last.
- `data\settings.toml` can be edited while the app runs.

Keys: Space play/pause, Ctrl+Left/Right previous/next, Ctrl+Up/Down volume, Ctrl+F, Ctrl+K or Ctrl+L search,
Ctrl+comma settings, Alt+Left/Right back/forward. The keyboard's media keys work while the app is open.

## How it works

- `src/api.rs`: Spotify's Web API with the user's own Client ID (login with PKCE, no client secret). The login is
  encrypted by Windows for this user (`src/secret.rs`).
- `src/player.rs`: starts Spotify Soloist and talks to it over a WebSocket on this PC. Soloist decodes and plays the
  sound itself.
- `src/app.rs`, `pages.rs`, `parts.rs`, `options.rs`: the window. `src/settings.rs`: everything that can be changed.
- `src/tray.rs`, `menu.rs`: the icon beside the clock and its small window. `src/update.rs`: looks for new versions.
- `src/lyrics.rs`: asks LRCLIB for lyrics.
- `src/deck.rs`: playing from other sites. `src/popout.rs`: the video's own window. `src/tube.rs`, `tube.html`: YouTube's
  Data API, the login to Google and the page with its embedded player. `src/cloud.rs`, `cloud.html`: the same for SoundCloud.
- `src/liked.rs`: Liked Songs from all sites. `src/mixed.rs`: playing them one after the other. `src/searches.rs`: the
  search everywhere and the last searches.
- `src/view.rs`: the web view those pages are in. `assets/WebView2Loader.dll` is Microsoft's and is packed into the program.
- `src/demo.rs`: a made-up Spotify for `--demo` and the tests.
- `vendor/rust-glass`: the UI kit, a modified copy taken from Rustify.

Not possible this way, because Spotify's official interfaces do not offer it: equalizer and effects, moving
covers (Canvas), song credits, the songs of playlists that belong to other people, an artist's top songs.

## Build

Rust (gnu toolchain) and MinGW, both without admin rights:

    winget install Rustlang.Rustup
    winget install BrechtSanders.WinLibs.POSIX.UCRT

`gcc` and `windres` have to be on the PATH. `.cargo/config.toml` is not in this repository, because it holds paths of one PC.

    cargo test                           # logic, login and playing against the made-up Spotify
    cargo test -- --include-ignored      # also clicks through the app and draws every page to target/pictures
    cargo build --release
    python release.py                    # tests, builds and packs share/Tonearm.zip
    python release.py --publish          # the same, and puts it on GitHub, from where every Tonearm updates itself

## Credits

- [rust-glass](https://github.com/MasterKPG/rust-glass), MIT or Apache 2.0, see `vendor/rust-glass`.
- The look follows [Rustify](https://github.com/Davidonchik/rustify) by Davidonchik (MIT). Its playback code is not
  used here.
