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
        let apps = host.app_bindings();
        if now.is_some() && (now != last || apps != bound) {
            bound = apps;
            host.app_focus(now.as_deref().unwrap_or_default());
            last = now;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Names of the running apps that have a Dock icon (macOS) or a window (Windows), for picking
/// apps to bind; the same names `frontmost` reports.
pub fn running() -> Vec<String> {
    let mut v = imp::running();
    v.sort_by_key(|n| n.to_lowercase());
    v.dedup();
    v
}

/// An app to pick from a list: `bind` is the name to bind pages/profiles to (what `frontmost`
/// reports), `open` what an Open App action launches.
#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub name: String,
    pub bind: Option<String>,
    pub open: Option<String>,
}

/// Installed and running apps, by name.
pub fn apps() -> Vec<App> {
    let mut v: Vec<App> = installed();
    for name in running() {
        match v.iter_mut().find(|a| a.name.eq_ignore_ascii_case(&name) || a.bind.as_deref().is_some_and(|b| b.eq_ignore_ascii_case(&name))) {
            Some(a) => a.bind = a.bind.take().or(Some(name)),
            None => v.push(App { bind: Some(name.clone()), open: cfg!(target_os = "macos").then(|| name.clone()), name }),
        }
    }
    v.sort_by_key(|a| a.name.to_lowercase());
    v.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    v
}

/// macOS: `.app` bundles in the Applications folders. Windows: Start menu shortcuts.
fn installed() -> Vec<App> {
    let mut out = vec![];
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").unwrap_or_default();
        for dir in ["/Applications".into(), "/Applications/Utilities".into(), "/System/Applications".into(), "/System/Applications/Utilities".into(), format!("{home}/Applications")] {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.extension().is_some_and(|x| x == "app") {
                    let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    out.push(App { bind: Some(name.clone()), open: Some(p.to_string_lossy().into_owned()), name });
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        fn walk(dir: &std::path::Path, out: &mut Vec<App>, depth: u8) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() && depth < 3 {
                    walk(&p, out, depth + 1);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")) {
                    let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    if !name.to_lowercase().contains("uninstall") {
                        // ponytail: binding needs the exe name, which a .lnk hides; running apps supply it.
                        out.push(App { bind: None, open: Some(p.to_string_lossy().into_owned()), name });
                    }
                }
            }
        }
        for var in ["ProgramData", "APPDATA"] {
            if let Ok(base) = std::env::var(var) {
                walk(&std::path::Path::new(&base).join(r"Microsoft\Windows\Start Menu\Programs"), &mut out, 0);
            }
        }
    }
    out
}

/// App names of `lsappinfo list` entries of type Foreground (apps with a Dock icon).
pub fn parse_list(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut name = None;
    for line in s.lines() {
        let t = line.trim_start();
        if t.split_once(") \"").is_some_and(|(n, _)| n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty()) {
            name = quoted(t).into_iter().next();
        } else if t.contains("type=\"Foreground\"") {
            out.extend(name.take());
        }
    }
    out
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

    pub fn running() -> Vec<String> {
        Command::new("lsappinfo").arg("list").output().map(|o| super::parse_list(&String::from_utf8_lossy(&o.stdout))).unwrap_or_default()
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use windows_sys::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM};
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible, GW_OWNER,
    };
    pub fn frontmost() -> Option<Vec<String>> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.is_null() {
            return None;
        }
        exe_names(hwnd)
    }

    /// Executables of the visible, titled top-level windows.
    pub fn running() -> Vec<String> {
        unsafe extern "system" fn each(hwnd: HWND, out: LPARAM) -> BOOL {
            let out = &mut *(out as *mut Vec<String>);
            if IsWindowVisible(hwnd) != 0 && GetWindowTextLengthW(hwnd) > 0 && GetWindow(hwnd, GW_OWNER).is_null() {
                if let Some(n) = exe_names(hwnd).and_then(|n| n.into_iter().next()) {
                    if !out.contains(&n) {
                        out.push(n);
                    }
                }
            }
            1
        }
        let mut out: Vec<String> = vec![];
        unsafe { EnumWindows(Some(each), &mut out as *mut _ as LPARAM) };
        out
    }

    fn exe_names(hwnd: HWND) -> Option<Vec<String>> {
        unsafe {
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

    pub fn running() -> Vec<String> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn parse_lsappinfo_list() {
        let s = " 3) \"Finder\" ASN:0x0-0x14014: \n    bundleID=\"com.apple.finder\"\n    pid = 696 type=\"Foreground\" flavor=3\n 4) \"loginwindow\" ASN:0x0-0x1:\n    pid = 1 type=\"UIElement\"\n10) \"Visual Studio Code\" ASN:0x0-0x2:\n    pid = 9 type=\"Foreground\"\n";
        assert_eq!(super::parse_list(s), vec!["Finder", "Visual Studio Code"]);
    }
    use super::*;
    #[test]
    fn parse_lsappinfo() {
        let out = "\"Visual Studio Code\" ASN:0x0-0x1: (in front)\n    bundleID=\"com.microsoft.VSCode\"\n    bundle path=[ NULL ]\n";
        assert_eq!(quoted(out), vec!["Visual Studio Code", "com.microsoft.VSCode"]);
        assert!(quoted("[ NULL ] ASN:0x0").is_empty());
    }
}
