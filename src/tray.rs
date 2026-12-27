//! The icon beside the clock, and the start together with Windows.

use crate::{Msg, Outbox};
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering::SeqCst};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// What the user did with the icon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Click {
    /// Asked for the menu, with the pointer here.
    Menu(i32, i32),
    /// Wants the window: a double click, or Tonearm was started a second time.
    Open,
}

const CLASS: &str = "TonearmTray";
const NOTE: u32 = WM_APP + 1;
const OPEN: u32 = WM_APP + 2;
/// The icon was chosen with the keyboard.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

static OUT: OnceLock<Outbox> = OnceLock::new();
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static SHOWN: AtomicBool = AtomicBool::new(false);
static TIP: Mutex<String> = Mutex::new(String::new());
/// The message Windows sends when the task bar starts again and has lost its icons.
static TASKBAR: AtomicU32 = AtomicU32::new(0);

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Shows the icon. `dir` tells copies of the app apart. The window must exist by now, because it
/// sets how Windows counts pixels for this program.
pub fn start(dir: &Path, out: Outbox) {
    if OUT.set(out).is_err() {
        return;
    }
    let title = wide(&dir.to_string_lossy());
    std::thread::spawn(move || {
        let class = wide(CLASS);
        // SAFETY: all texts end with a zero and live as long as this thread, which owns the window.
        unsafe {
            TASKBAR.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), SeqCst);
            let module = GetModuleHandleW(std::ptr::null());
            let c = WNDCLASSW { lpfnWndProc: Some(answer), hInstance: module, lpszClassName: class.as_ptr(), ..Default::default() };
            RegisterClassW(&c);
            // Never shown. A window without a parent also hears about a new task bar.
            let none = std::ptr::null_mut();
            let w = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, none, none, module, std::ptr::null());
            if w.is_null() {
                return;
            }
            WINDOW.store(w as isize, SeqCst);
            add(w);
            let mut m: MSG = std::mem::zeroed();
            while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
                DispatchMessageW(&m);
            }
        }
    });
}

fn data(w: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: w, uID: 1, ..Default::default() }
}

fn put_tip(d: &mut NOTIFYICONDATAW) {
    let text = TIP.lock().unwrap_or_else(PoisonError::into_inner);
    let end = d.szTip.len() - 1;
    for (to, c) in d.szTip[..end].iter_mut().zip(text.encode_utf16()) {
        *to = c;
    }
    d.uFlags |= NIF_TIP | NIF_SHOWTIP;
}

fn add(w: HWND) {
    let mut d = data(w);
    d.uFlags = NIF_MESSAGE | NIF_ICON;
    d.uCallbackMessage = NOTE;
    put_tip(&mut d);
    // SAFETY: icon 1 is the one build.rs puts into the program; the struct has the size given.
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        d.hIcon = LoadImageW(GetModuleHandleW(std::ptr::null()), 1 as _, IMAGE_ICON, x, y, LR_SHARED);
        let ok = Shell_NotifyIconW(NIM_ADD, &d) != 0;
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &d);
        SHOWN.store(ok, SeqCst);
    }
}

unsafe extern "system" fn answer(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let click = match m {
        NOTE => match lp as u32 & 0xFFFF {
            WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT => Some(Click::Menu(wp as u16 as i16 as i32, (wp >> 16) as u16 as i16 as i32)),
            WM_LBUTTONDBLCLK => Some(Click::Open),
            _ => None,
        },
        OPEN => Some(Click::Open),
        _ => {
            if m != 0 && m == TASKBAR.load(SeqCst) {
                add(w);
            }
            // SAFETY: passes on what Windows sent.
            return unsafe { DefWindowProcW(w, m, wp, lp) };
        }
    };
    if let (Some(c), Some(out)) = (click, OUT.get()) {
        out.send(Msg::Tray(c));
    }
    0
}

/// Whether the icon is there, so the window may hide.
pub fn shown() -> bool {
    SHOWN.load(SeqCst)
}

/// The text beside the pointer. It is also there for an icon that comes later.
pub fn tip(text: &str) {
    *TIP.lock().unwrap_or_else(PoisonError::into_inner) = text.into();
    if shown() {
        let mut d = data(WINDOW.load(SeqCst) as HWND);
        put_tip(&mut d);
        // SAFETY: the struct has the size given.
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }
}

pub fn remove() {
    if SHOWN.swap(false, SeqCst) {
        // SAFETY: the struct has the size given.
        unsafe { Shell_NotifyIconW(NIM_DELETE, &data(WINDOW.load(SeqCst) as HWND)) };
    }
}

/// Brings up the Tonearm that already runs with this folder. `false` if there is none to ask.
pub fn open_running(dir: &Path) -> bool {
    let (class, title) = (wide(CLASS), wide(&dir.to_string_lossy()));
    // SAFETY: both texts end with a zero; a window that is gone makes the calls fail.
    unsafe {
        let w = FindWindowW(class.as_ptr(), title.as_ptr());
        if w.is_null() {
            return false;
        }
        let mut program = 0;
        GetWindowThreadProcessId(w, &mut program);
        // Only the program in front may hand that place to another one.
        AllowSetForegroundWindow(program);
        PostMessageW(w, OPEN, 0, 0) != 0
    }
}

/// The monitor at this place without its task bar: left, top, right, bottom.
pub fn work_area(x: i32, y: i32) -> [i32; 4] {
    let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: the struct has the size given.
    unsafe { GetMonitorInfoW(MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST), &mut i) };
    let r = i.rcWork;
    [r.left, r.top, r.right, r.bottom]
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Whether Windows starts Tonearm.
pub fn autostart() -> bool {
    let (kind, value, size) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: both texts end with a zero; only asks whether the value exists.
    unsafe { RegGetValueW(HKEY_CURRENT_USER, wide(RUN).as_ptr(), wide("Tonearm").as_ptr(), RRF_RT_REG_SZ, kind, value, size) == 0 }
}

pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let (key, name) = (wide(RUN), wide("Tonearm"));
    let e = if on {
        let line = wide(&format!("\"{}\" --tray", std::env::current_exe()?.display()));
        // SAFETY: all texts end with a zero and the size is that of `line` in bytes.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ, line.as_ptr().cast(), line.len() as u32 * 2) }
    } else {
        // SAFETY: both texts end with a zero.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) }
    };
    if e == 0 { Ok(()) } else { Err(std::io::Error::from_raw_os_error(e as i32)) }
}
