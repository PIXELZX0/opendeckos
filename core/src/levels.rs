//! Current volume and screen brightness, for the dials that show them.
use crate::host::Host;
use crate::profile::DialControl;
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Levels {
    /// (percent, muted); None while unknown.
    pub volume: Option<(u8, bool)>,
    pub screen: Option<u8>,
}

/// Which level a key just changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Level {
    Volume,
    Screen,
}

/// How often the volume is read while a dial shows it, to follow changes made elsewhere.
const VOLUME_EVERY: Duration = Duration::from_secs(2);
/// The same for the screen; asking an external monitor is slow.
const SCREEN_EVERY: Duration = Duration::from_secs(30);

/// Blocking loop: keeps the levels up to date while a connected deck shows a dial that needs them.
pub fn watch(host: Arc<Host>) {
    let mut screen_read: Option<Instant> = None;
    loop {
        let [_, screen_changed] = host.wait_levels(VOLUME_EVERY);
        if host.shows_dial(DialControl::Volume) {
            let v = volume();
            host.update_levels(|l| l.volume = v);
        }
        if !host.shows_dial(DialControl::ScreenBrightness) {
            screen_read = None;
        } else if screen_changed || screen_read.is_none_or(|t| t.elapsed() > SCREEN_EVERY) {
            let v = screen();
            host.update_levels(|l| l.screen = v);
            screen_read = Some(Instant::now());
        }
    }
}

/// macOS has no public way to read it.
#[cfg(target_os = "macos")]
fn screen() -> Option<u8> {
    None
}

#[cfg(not(target_os = "macos"))]
fn screen() -> Option<u8> {
    // Changes are applied in the background: read the value they end at.
    let start = Instant::now();
    while crate::screen::busy() && start.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(30));
    }
    crate::screen::level()
}

#[cfg(not(windows))]
fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let o = std::process::Command::new(cmd).args(args).env("LC_ALL", "C").output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

#[cfg(target_os = "macos")]
fn volume() -> Option<(u8, bool)> {
    let script = "set v to (get volume settings)\nreturn (output volume of v as text) & \" \" & (output muted of v as text)";
    let out = output("osascript", &["-e", script])?;
    let (level, muted) = out.trim().split_once(' ')?;
    Some((level.parse().ok()?, muted == "true"))
}

/// Same tools as the volume keys, in the same order (see `hotkey::media_commands`).
#[cfg(not(any(target_os = "macos", windows)))]
fn volume() -> Option<(u8, bool)> {
    output("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .and_then(|s| parse_wpctl(&s))
        .or_else(|| {
            let v = output("pactl", &["get-sink-volume", "@DEFAULT_SINK@"])?;
            parse_percent(&v, output("pactl", &["get-sink-mute", "@DEFAULT_SINK@"])?.contains("yes"))
        })
        .or_else(|| {
            let v = output("amixer", &["get", "Master"])?;
            parse_percent(&v, v.contains("[off]"))
        })
}

/// "Volume: 0.40 [MUTED]"
#[cfg(not(any(target_os = "macos", windows)))]
fn parse_wpctl(s: &str) -> Option<(u8, bool)> {
    let v: f32 = s.split_whitespace().nth(1)?.parse().ok()?;
    Some(((v * 100.).round() as u8, s.contains("MUTED")))
}

/// First "40%" in the text.
#[cfg(not(any(target_os = "macos", windows)))]
fn parse_percent(s: &str, muted: bool) -> Option<(u8, bool)> {
    let before = &s[..s.find('%')?];
    let digits = before.rsplit(|c: char| !c.is_ascii_digit()).next()?;
    Some((digits.parse::<u32>().ok()?.min(255) as u8, muted))
}

#[cfg(windows)]
fn volume() -> Option<(u8, bool)> {
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED};
    // SAFETY: plain COM calls on interfaces the crate types and releases. Only the `watch` thread
    // gets here; initialising COM on it again is harmless.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let out: IAudioEndpointVolume = devices.GetDefaultAudioEndpoint(eRender, eConsole).ok()?.Activate(CLSCTX_ALL, None).ok()?;
        Some(((out.GetMasterVolumeLevelScalar().ok()? * 100.).round() as u8, out.GetMute().ok()?.as_bool()))
    }
}

#[cfg(all(test, not(any(target_os = "macos", windows))))]
mod tests {
    use super::*;
    #[test]
    fn parses_volume() {
        assert_eq!(parse_wpctl("Volume: 0.40\n"), Some((40, false)));
        assert_eq!(parse_wpctl("Volume: 1.00 [MUTED]\n"), Some((100, true)));
        assert_eq!(parse_percent("Volume: front-left: 26214 /  40% / -23.88 dB", true), Some((40, true)));
        assert_eq!(parse_percent("  Mono: Playback 55 [87%] [-9.00dB] [on]", false), Some((87, false)));
        assert_eq!(parse_percent("nothing", false), None);
    }
}
