//! A window of its own for YouTube's video. It stays above all others and cannot be minimized,
//! because the video has to be seen while it plays.

use crate::deck::Place;
use crate::player::Cmd;
use crate::tray::{wide, work_area};
use crate::{Msg, Outbox};
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_SPACE};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static OUT: OnceLock<Outbox> = OnceLock::new();

pub struct Popout(HWND);

impl Popout {
    /// Opens it in the lower right corner of the monitor at `x`, `y`, without taking the keyboard.
    /// The program's main thread has to do this, because the web view lives there.
    pub fn open(out: Outbox, scale: f64, x: i32, y: i32) -> std::io::Result<Popout> {
        let _ = OUT.set(out);
        let (class, title) = (wide("TonearmVideo"), wide("Tonearm video"));
        let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_CLIPCHILDREN;
        let [w, h] = [480.0, 270.0].map(|v| (v * scale).round() as i32);
        // SAFETY: the texts end with a zero and live through the calls; the attribute has the size given.
        unsafe {
            let module = GetModuleHandleW(null());
            let c = WNDCLASSW {
                lpfnWndProc: Some(answer),
                hInstance: module,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: GetStockObject(BLACK_BRUSH),
                lpszClassName: class.as_ptr(),
                ..Default::default()
            };
            // Fails from the second time on, when the class is there already.
            RegisterClassW(&c);
            let own = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), style, x, y, w, h, null_mut(), null_mut(), module, null());
            if own.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let dark = 1i32;
            DwmSetWindowAttribute(own, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&raw const dark).cast(), 4);
            let ([fw, fh], [_, _, right, bottom]) = (frame(own), work_area(x, y));
            let (w, h) = (w + fw, h + fh);
            SetWindowPos(own, HWND_TOPMOST, right - w - 24, bottom - h - 24, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            Ok(Popout(own))
        }
    }

    pub fn handle(&self) -> isize {
        self.0 as isize
    }

    /// The room for the video, in pixels.
    pub fn size(&self) -> [i32; 2] {
        inside(self.0)
    }
}

impl Drop for Popout {
    fn drop(&mut self) {
        // SAFETY: made by this thread and destroyed only here.
        unsafe { DestroyWindow(self.0) };
    }
}

fn inside(w: HWND) -> [i32; 2] {
    let mut r = RECT::default();
    // SAFETY: the struct lives through the call.
    unsafe { GetClientRect(w, &mut r) };
    [r.right, r.bottom]
}

/// What the title and the edges add to the size.
fn frame(w: HWND) -> [i32; 2] {
    let mut r = RECT::default();
    // SAFETY: the struct lives through the call.
    unsafe { GetWindowRect(w, &mut r) };
    let [iw, ih] = inside(w);
    [r.right - r.left - iw, r.bottom - r.top - ih]
}

unsafe extern "system" fn answer(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let say = |m: Msg| {
        if let Some(out) = OUT.get() {
            out.send(m);
        }
    };
    match m {
        // It is closed once the video is out of it.
        WM_CLOSE => say(Msg::Video(Place::Page)),
        WM_KEYDOWN if wp == VK_ESCAPE as usize => say(Msg::Video(Place::Page)),
        WM_KEYDOWN if wp == VK_SPACE as usize => say(Msg::MediaKey(Cmd::Play(None))),
        WM_GETMINMAXINFO => {
            // YouTube wants its player to be at least 200 pixels high.
            let [fw, fh] = frame(w);
            // SAFETY: Windows sends a pointer to this struct with this message.
            unsafe { (*(lp as *mut MINMAXINFO)).ptMinTrackSize = windows_sys::Win32::Foundation::POINT { x: 356 + fw, y: 200 + fh } };
        }
        _ => {
            if m == WM_SIZE {
                say(Msg::VideoSized);
            }
            // SAFETY: passes on what Windows sent.
            return unsafe { DefWindowProcW(w, m, wp, lp) };
        }
    }
    0
}
