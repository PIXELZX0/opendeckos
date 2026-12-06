//! Follows the frontmost application so pages bound to an app (`Page::apps`) show automatically.
use crate::Host;
use std::sync::Arc;
use std::time::Duration;

/// Identifiers of the frontmost app: name and bundle id (macOS), exe name with and without
/// `.exe` (Windows), process name (Linux X11 via xdotool). None when it cannot be determined.
pub fn frontmost() -> Option<Vec<String>> {
    let ids = imp::frontmost()?;
    let ids: Vec<String> = ids.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    (!ids.is_empty()).then_some(ids)
}

/// Poll the frontmost app once a second and tell the host when it changes.
pub fn watch(host: Arc<Host>) {
    let (mut last, mut bound) = (None, vec![]);
    loop {
        let now = frontmost();
        // Re-check when the app changes or when the app bindings were edited.
        let apps: Vec<Vec<String>> = host.profile().pages.into_iter().map(|p| p.apps).collect();
        if now.is_some() && (now != last || apps != bound) {
            bound = apps;
            host.app_focus(now.as_deref().unwrap_or_default());
            last = now;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Quoted strings in `lsappinfo` output: `"Safari" ASN:... bundleID="com.apple.Safari"`.
pub fn quoted(s: &str) -> Vec<String> {
    s.split('"').skip(1).step_by(2).map(str::to_string).collect()
}

#[cfg(target_os = "macos")]
mod imp {
    use std::process::Command;
    pub fn frontmost() -> Option<Vec<String>> {
        // lsappinfo ships with macOS and needs no Accessibility/Automation permission.
        let asn = Command::new("lsappinfo").arg("front").output().ok()?;
        let asn = String::from_utf8_lossy(&asn.stdout).trim().to_string();
        if asn.is_empty() {
            return None;
        }
        let out = Command::new("lsappinfo").args(["info", "-only", "name", "-only", "bundleid", &asn]).output().ok()?;
        Some(super::quoted(&String::from_utf8_lossy(&out.stdout)))
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    pub fn frontmost() -> Option<Vec<String>> {
        unsafe {
            let hwnd = GetForegroundWindow();
            if hwnd.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            let path = std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
            let file = path.file_name()?.to_string_lossy().into_owned();
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            Some(vec![file, stem])
        }
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    use std::process::Command;
    // ponytail: X11 only via xdotool; Wayland has no portable "active window" API.
    pub fn frontmost() -> Option<Vec<String>> {
        let out = Command::new("xdotool").args(["getactivewindow", "getwindowpid"]).output().ok()?;
        let pid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let comm = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
        Some(vec![comm])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parse_lsappinfo() {
        let out = "\"Visual Studio Code\" ASN:0x0-0x1: (in front)\n    bundleID=\"com.microsoft.VSCode\"\n    bundle path=[ NULL ]\n";
        assert_eq!(quoted(out), vec!["Visual Studio Code", "com.microsoft.VSCode"]);
        assert!(quoted("[ NULL ] ASN:0x0").is_empty());
    }
}
