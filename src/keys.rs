//! The media keys of the keyboard, also while another window is in front.

use crate::player::Cmd;
use crate::{Msg, Outbox};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

static THREAD: AtomicU32 = AtomicU32::new(0);
static OUT: OnceLock<Outbox> = OnceLock::new();

pub fn start(out: Outbox, on: bool) {
    let _ = OUT.set(out);
    set(on);
}

pub fn set(on: bool) {
    let old = THREAD.swap(0, Ordering::SeqCst);
    if old != 0 {
        // SAFETY: only posts a message; an id that is gone makes it fail.
        unsafe { PostThreadMessageW(old, WM_QUIT, 0, 0) };
    }
    if on && let Some(out) = OUT.get().cloned() {
        std::thread::spawn(move || listen(&out));
    }
}

fn listen(out: &Outbox) {
    // SAFETY: the keys belong to this thread, which also takes their messages. They are released
    // when it ends.
    unsafe {
        THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
        for key in [VK_MEDIA_PLAY_PAUSE, VK_MEDIA_NEXT_TRACK, VK_MEDIA_PREV_TRACK] {
            RegisterHotKey(std::ptr::null_mut(), key as i32, MOD_NOREPEAT, key as u32);
        }
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
            if m.message == WM_HOTKEY {
                let cmd = match m.wParam as u16 {
                    VK_MEDIA_NEXT_TRACK => Cmd::Next,
                    VK_MEDIA_PREV_TRACK => Cmd::Previous,
                    _ => Cmd::Play(None),
                };
                out.send(Msg::MediaKey(cmd));
            }
        }
    }
}
