//! Brightness of the computer's own screens, on systems without a brightness key to send
//! (Linux and Windows; macOS gets the real key, see `hotkey::send_phase`).
use crate::hotkey::Phase;
use std::sync::Mutex;

/// Percent per press.
const STEP: i32 = 10;

/// (percent still to apply, worker running)
static PENDING: Mutex<(i32, bool)> = Mutex::new((0, false));

/// A brightness key: a tap is applied before returning; a deck key goes to the background, since
/// monitors take up to a second to answer. Presses made meanwhile (a dial) are added up.
pub fn key(up: bool, phase: Phase) -> anyhow::Result<()> {
    let delta = if up { STEP } else { -STEP };
    match phase {
        Phase::Up => return Ok(()),
        Phase::Click => return change(delta),
        Phase::Down => {}
    }
    let mut p = PENDING.lock().unwrap();
    p.0 += delta;
    if !p.1 {
        p.1 = true;
        std::thread::spawn(|| loop {
            let delta = {
                let mut p = PENDING.lock().unwrap();
                if p.0 == 0 {
                    p.1 = false;
                    return;
                }
                std::mem::take(&mut p.0).clamp(-100, 100)
            };
            if let Err(e) = change(delta) {
                eprintln!("screen brightness: {e:#}");
            }
        });
    }
    Ok(())
}

/// Presses are still being applied.
pub fn busy() -> bool {
    PENDING.lock().unwrap().1
}

/// Current brightness in percent.
#[cfg(not(windows))]
pub fn level() -> Option<u8> {
    let run = |cmd: &str, args: &[&str]| {
        let o = std::process::Command::new(cmd).args(args).output().ok()?;
        o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    run("brightnessctl", &["-m", "-c", "backlight"]).and_then(|s| parse_panel(&s)).or_else(|| parse_ddc(&run("ddcutil", &["--brief", "getvcp", "10"])?))
}

/// "intel_backlight,backlight,500,50%,1000"
#[cfg(not(windows))]
fn parse_panel(s: &str) -> Option<u8> {
    s.lines().next()?.split(',').nth(3)?.trim_end_matches('%').parse().ok()
}

/// "VCP 10 C 50 100": current and maximum.
#[cfg(not(windows))]
fn parse_ddc(s: &str) -> Option<u8> {
    let mut v = s.lines().find(|l| l.starts_with("VCP 10 "))?.split(' ').skip(3).map(|n| n.parse::<u32>().ok());
    let (cur, max) = (v.next()??, v.next()??);
    (max > 0).then(|| (cur * 100 / max).min(100) as u8)
}

/// External monitors only: asking the laptop panel means starting PowerShell.
#[cfg(windows)]
pub fn level() -> Option<u8> {
    change_ddc(0)
}

/// Laptop panels through `brightnessctl`, else an external monitor through `ddcutil` (DDC/CI).
#[cfg(not(windows))]
fn change(delta: i32) -> anyhow::Result<()> {
    for (cmd, args) in commands(delta) {
        let ran = std::process::Command::new(cmd).args(args).output();
        if ran.is_ok_and(|o| o.status.success()) {
            return Ok(());
        }
    }
    anyhow::bail!("no adjustable screen found; needs brightnessctl (laptop panel) or ddcutil (external monitor with DDC/CI)")
}

#[cfg(not(windows))]
fn commands(delta: i32) -> [(&'static str, Vec<String>); 2] {
    let (sign, n) = (if delta < 0 { "-" } else { "+" }, delta.abs());
    let args = |s: String| s.split(' ').map(String::from).collect();
    [("brightnessctl", args(format!("-q -c backlight -n1 set {n}%{sign}"))), ("ddcutil", args(format!("setvcp 10 {sign} {n}")))]
}

/// External monitors through DDC/CI and the laptop panel through WMI, whichever are there.
#[cfg(windows)]
fn change(delta: i32) -> anyhow::Result<()> {
    let external = change_ddc(delta).is_some();
    let panel = change_panel(delta);
    anyhow::ensure!(external || panel, "no adjustable screen found (external monitors need DDC/CI turned on in their menu)");
    Ok(())
}

#[cfg(windows)]
fn change_panel(delta: i32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let script = format!(
        "$ErrorActionPreference='Stop'; $n='root/WMI'; \
         $b=(Get-CimInstance -Namespace $n WmiMonitorBrightness | Select-Object -First 1).CurrentBrightness; \
         if ($null -eq $b) {{ exit 1 }}; $v=[Math]::Max(5,[Math]::Min(100,$b+({delta}))); \
         Get-CimInstance -Namespace $n WmiMonitorBrightnessMethods | \
         Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=[uint32]0;Brightness=[byte]$v}} | Out-Null"
    );
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success())
}

/// New brightness in percent of the first monitor that took it; `delta` 0 only reads.
#[cfg(windows)]
fn change_ddc(delta: i32) -> Option<u8> {
    use windows_sys::Win32::Devices::Display::{
        DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR, SetMonitorBrightness, PHYSICAL_MONITOR,
    };
    use windows_sys::Win32::Foundation::{BOOL, LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR};

    unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        // SAFETY: `out` is the Vec passed to EnumDisplayMonitors below, which outlives the call.
        unsafe { (*(out as *mut Vec<HMONITOR>)).push(m) };
        1
    }
    let mut screens: Vec<HMONITOR> = vec![];
    let mut done = None;
    // SAFETY: plain Win32 calls; every buffer is sized by the count Windows reported.
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(collect), &mut screens as *mut _ as LPARAM);
        for s in screens {
            let mut n = 0;
            if GetNumberOfPhysicalMonitorsFromHMONITOR(s, &mut n) == 0 || n == 0 {
                continue;
            }
            let mut mons: Vec<PHYSICAL_MONITOR> = vec![std::mem::zeroed(); n as usize];
            if GetPhysicalMonitorsFromHMONITOR(s, n, mons.as_mut_ptr()) == 0 {
                continue;
            }
            for m in &mons {
                // Copied out: the struct is packed.
                let h = m.hPhysicalMonitor;
                let (mut min, mut cur, mut max) = (0, 0, 0);
                if GetMonitorBrightness(h, &mut min, &mut cur, &mut max) != 0 && max > min {
                    let new = (cur as i32 + (max - min) as i32 * delta / 100).clamp(min as i32, max as i32);
                    if delta == 0 || SetMonitorBrightness(h, new as u32) != 0 {
                        done = done.or(Some(((new as u32 - min) * 100 / (max - min)) as u8));
                    }
                }
            }
            DestroyPhysicalMonitors(n, mons.as_ptr());
        }
    }
    done
}

#[cfg(all(test, not(windows)))]
mod tests {
    #[test]
    fn commands() {
        let c = |d| super::commands(d).map(|(c, a)| format!("{c} {}", a.join(" ")));
        assert_eq!(c(10), ["brightnessctl -q -c backlight -n1 set 10%+", "ddcutil setvcp 10 + 10"]);
        assert_eq!(super::parse_panel("intel_backlight,backlight,500,50%,1000\n"), Some(50));
        assert_eq!(super::parse_ddc("VCP 10 C 40 80\n"), Some(50));
        assert_eq!(super::parse_ddc("VCP 10 ERR\n"), None);
        assert_eq!(c(-30), ["brightnessctl -q -c backlight -n1 set 30%-", "ddcutil setvcp 10 - 30"]);
    }
}
