//! The web view that comes with Windows, as a part of the window. It holds a page with the player of
//! another site (`deck.rs`).

use crate::deck::{Place, Site};
use crate::popout::Popout;
use crate::{Msg, Outbox};
use rust_glass::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use rust_glass::winit::window::Window;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::http::Response;
use wry::{NewWindowResponse, Rect, Theme, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

/// YouTube wants to know which app a player is in: an address made from the app's name.
const PAGE: &str = "com://tonearm.player/";

pub struct View {
    site: Site,
    dir: PathBuf,
    out: Outbox,
    context: Option<WebContext>,
    web: Option<WebView>,
    /// Where it is on screen, in pixels.
    shown: Option<[i32; 4]>,
    /// The window of its own it is in.
    own: Option<Popout>,
    /// Where the user wants it.
    pub place: Place,
}

impl View {
    pub fn new(site: Site, dir: PathBuf, out: Outbox) -> View {
        View { site, dir, out, context: None, web: None, shown: None, own: None, place: Place::Page }
    }

    /// Shows the page there, or hides it. The first time, it is opened.
    pub fn show(&mut self, window: &Window, now: Option<[i32; 4]>, dark: bool) -> Result<(), String> {
        if self.shown == now {
            return Ok(());
        }
        if let Some(at) = now {
            if self.web.is_none() {
                self.web = Some(self.create(window, at, dark)?);
            }
            if let Some(v) = &self.web {
                let _ = v.set_bounds(bounds(at));
            }
        }
        if now.is_some() != self.shown.is_some() && let Some(v) = &self.web {
            let _ = v.set_visible(now.is_some());
        }
        self.shown = now;
        Ok(())
    }

    pub fn on_screen(&self) -> bool {
        self.shown.is_some() || self.popped()
    }

    /// Whether it is in a window of its own.
    pub fn popped(&self) -> bool {
        self.own.is_some()
    }

    /// Moves the page into a window of its own. It goes on playing.
    pub fn pop(&mut self, window: &Window, dark: bool) -> Result<(), String> {
        if self.popped() {
            return Ok(());
        }
        if self.web.is_none() {
            self.web = Some(self.create(window, [-2000, 0, 480, 270], dark)?);
        }
        let at = window.outer_position().unwrap_or_default();
        let own = Popout::open(self.out.clone(), window.scale_factor(), at.x, at.y).map_err(|e| e.to_string())?;
        if let Some(v) = &self.web {
            v.reparent(own.handle()).and_then(|()| v.set_visible(true)).map_err(|e| e.to_string())?;
        }
        (self.own, self.shown) = (Some(own), None);
        self.fit();
        Ok(())
    }

    /// As large as the window of its own.
    pub fn fit(&self) {
        if let (Some(v), Some(own)) = (&self.web, &self.own) {
            let [w, h] = own.size();
            let _ = v.set_bounds(bounds([0, 0, w, h]));
        }
    }

    /// Back into Tonearm's window, hidden until it is shown there.
    pub fn unpop(&mut self, window: &Window) {
        let Some(own) = self.own.take() else { return };
        if let (Some(v), Ok(RawWindowHandle::Win32(h))) = (&self.web, window.window_handle().map(|h| h.as_raw())) {
            let _ = v.set_visible(false);
            let _ = v.reparent(h.hwnd.get());
        }
        drop(own);
    }

    fn create(&mut self, window: &Window, at: [i32; 4], dark: bool) -> Result<WebView, String> {
        prepare_loader(&self.dir)?;
        let context = self.context.get_or_insert_with(|| WebContext::new(Some(self.dir.clone())));
        let (out, open, site) = (self.out.clone(), self.out.clone(), self.site);
        WebViewBuilder::new_with_web_context(context)
            .with_custom_protocol("com".into(), move |_, _| {
                let page = Response::builder().header("Content-Type", "text/html; charset=utf-8").header("Referrer-Policy", "strict-origin-when-cross-origin");
                page.body(site.page().as_bytes().into()).expect("fixed headers")
            })
            .with_https_scheme(true)
            .with_url(PAGE)
            .with_ipc_handler(move |m| {
                if let Ok(w) = serde_json::from_str(m.body()) {
                    out.send(Msg::Site(site, w));
                }
            })
            .with_bounds(bounds(at))
            .with_theme(if dark { Theme::Dark } else { Theme::Light })
            // Without the first, the web view would be opened with Windows' protection from bad pages off.
            // The buttons are Tonearm's, so the page itself is not clicked before it plays.
            .with_additional_browser_args("--disable-features=msWebOOUI,msPdfOOUI --autoplay-policy=no-user-gesture-required")
            // Links go to the browser.
            .with_new_window_req_handler(move |url, _| {
                if url.starts_with("https://") || url.starts_with("http://") {
                    open.send(Msg::Open(url));
                }
                NewWindowResponse::Deny
            })
            .build_as_child(window)
            .map_err(|e| e.to_string())
    }

    pub fn run(&self, script: &str) {
        if let Some(v) = &self.web {
            let _ = v.evaluate_script(script);
        }
    }

    /// The keyboard belongs to the window again.
    pub fn unfocus(&self) {
        if let Some(v) = self.web.as_ref().filter(|_| self.on_screen()) {
            let _ = v.focus_parent();
        }
    }

    pub fn close(&mut self) {
        // The window goes last: it would take the page with it.
        (self.web, self.own, self.shown) = (None, None, None);
    }
}

fn bounds([x, y, w, h]: [i32; 4]) -> Rect {
    Rect { position: PhysicalPosition::new(x, y).into(), size: PhysicalSize::new(w, h).into() }
}

// With MinGW, Microsoft's loader for the web view can only be linked as a DLL, and Tonearm would not
// start without that file beside it. So it is kept inside the program and loaded when it is needed.
// These two functions take the place of the DLL's own when the program is linked.

static LOADER: OnceLock<usize> = OnceLock::new();

fn prepare_loader(dir: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    if LOADER.get().is_some() {
        return Ok(());
    }
    let bytes = include_bytes!("../assets/WebView2Loader.dll");
    let file = dir.join("WebView2Loader.dll");
    if std::fs::read(&file).ok().as_deref() != Some(bytes) {
        std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, bytes)).map_err(|e| e.to_string())?;
    }
    let wide: Vec<u16> = file.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the path ends with a zero. The library stays loaded until the program ends.
    let m = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(wide.as_ptr()) };
    if m.is_null() {
        return Err(format!("WebView2Loader.dll: {}", std::io::Error::last_os_error()));
    }
    let _ = LOADER.set(m as usize);
    Ok(())
}

type Pointer = *mut std::ffi::c_void;
/// "The specified module could not be found."
const NO_MODULE: i32 = 0x8007_007E_u32 as i32;

fn from_loader(name: &std::ffi::CStr) -> Option<unsafe extern "system" fn() -> isize> {
    let m = *LOADER.get()?;
    // SAFETY: the library is loaded and the name ends with a zero.
    unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(m as _, name.as_ptr().cast()) }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn CreateCoreWebView2EnvironmentWithOptions(folder: Pointer, data: Pointer, options: Pointer, done: Pointer) -> i32 {
    let Some(f) = from_loader(c"CreateCoreWebView2EnvironmentWithOptions") else { return NO_MODULE };
    // SAFETY: this is the function's documented signature; the arguments are passed on unchanged.
    unsafe { std::mem::transmute::<_, unsafe extern "system" fn(Pointer, Pointer, Pointer, Pointer) -> i32>(f)(folder, data, options, done) }
}

#[unsafe(no_mangle)]
unsafe extern "system" fn GetAvailableCoreWebView2BrowserVersionString(folder: Pointer, version: Pointer) -> i32 {
    let Some(f) = from_loader(c"GetAvailableCoreWebView2BrowserVersionString") else { return NO_MODULE };
    // SAFETY: as above.
    unsafe { std::mem::transmute::<_, unsafe extern "system" fn(Pointer, Pointer) -> i32>(f)(folder, version) }
}
