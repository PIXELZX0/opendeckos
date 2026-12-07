//! Windows notification-area (tray) icon: OpenDeck OS keeps driving the decks after its window is
//! closed. Closing hides the window; the tray icon brings it back (click) or quits (right-click menu).
//! gpui's own `hide` is a no-op on Windows, so this talks to Win32 directly.
use std::sync::atomic::{AtomicPtr, Ordering};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const TRAY_MSG: u32 = WM_APP + 1;
const CMD_OPEN: usize = 1;
const CMD_QUIT: usize = 2;

/// The editor window (shown / hidden from the tray).
static MAIN: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());
/// Hidden window that receives the tray icon's messages.
static SINK: AtomicPtr<core::ffi::c_void> = AtomicPtr::new(std::ptr::null_mut());

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn icon_data(sink: HWND) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = sink;
    nid.uID = 1;
    nid
}

pub fn hide() {
    let main = MAIN.load(Ordering::SeqCst);
    if !main.is_null() {
        unsafe { ShowWindow(main, SW_HIDE) };
    }
}

pub fn show() {
    let main = MAIN.load(Ordering::SeqCst);
    if !main.is_null() {
        unsafe {
            ShowWindow(main, SW_SHOW);
            ShowWindow(main, SW_RESTORE);
            SetForegroundWindow(main);
        }
    }
}

fn quit() {
    let sink = SINK.load(Ordering::SeqCst);
    unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(sink)) };
    // ponytail: hard exit; profiles are saved as they are edited, so nothing waits on shutdown.
    std::process::exit(0);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == TRAY_MSG {
        match (lparam & 0xffff) as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => show(),
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let menu = CreatePopupMenu();
                AppendMenuW(menu, MF_STRING, CMD_OPEN, wide("Open OpenDeck OS").as_ptr());
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
                AppendMenuW(menu, MF_STRING, CMD_QUIT, wide("Quit OpenDeck OS").as_ptr());
                let mut pt = POINT { x: 0, y: 0 };
                GetCursorPos(&mut pt);
                // Needed so the menu closes when clicking elsewhere.
                SetForegroundWindow(hwnd);
                let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, std::ptr::null());
                DestroyMenu(menu);
                match cmd as usize {
                    CMD_OPEN => show(),
                    CMD_QUIT => quit(),
                    _ => {}
                }
            }
            _ => {}
        }
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Add the tray icon for editor window `main`. Call once, on the UI thread.
/// ponytail: the icon is not re-added if Explorer restarts (TaskbarCreated); add if that bites.
pub fn install(main: HWND) {
    MAIN.store(main, Ordering::SeqCst);
    unsafe {
        let inst = GetModuleHandleW(std::ptr::null());
        let class = wide("OpenDeckOSTray");
        let mut wc: WNDCLASSW = std::mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = inst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassW(&wc);
        let sink = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), inst, std::ptr::null());
        if sink.is_null() {
            return eprintln!("tray: window not created");
        }
        SINK.store(sink, Ordering::SeqCst);
        let mut nid = icon_data(sink);
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = TRAY_MSG;
        // Resource 1: the app icon winresource embeds (build.rs); stock icon when run unbundled.
        nid.hIcon = LoadIconW(inst, 1 as _);
        if nid.hIcon.is_null() {
            nid.hIcon = LoadIconW(std::ptr::null_mut(), IDI_APPLICATION);
        }
        let tip = wide("OpenDeck OS");
        nid.szTip[..tip.len()].copy_from_slice(&tip);
        if Shell_NotifyIconW(NIM_ADD, &nid) == 0 {
            eprintln!("tray: icon not added");
        }
    }
}
