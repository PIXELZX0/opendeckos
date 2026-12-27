//! What the computer is playing (title, artist, cover), for the Media dial.
use crate::host::Host;
use crate::profile::DialControl;
use image::{imageops::FilterType, DynamicImage};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// Where the cover comes from: a URL on Linux and for Spotify on macOS.
    pub art: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub track: Track,
    pub cover: Option<Arc<DynamicImage>>,
}

/// How often the player is asked while a dial shows it. macOS starts a slower tool for it.
const EVERY: Duration = Duration::from_millis(if cfg!(target_os = "macos") { 2000 } else { 1000 });
/// Covers often arrive later than the title: ask this many times per track.
const COVER_TRIES: u8 = 4;
/// Largest cover file read.
const MAX_COVER: u64 = 10_000_000;

/// Blocking loop: follows the player while a connected deck shows a Media dial.
pub fn watch(host: Arc<Host>) {
    let mut last: Option<Media> = None;
    let mut tries = 0;
    loop {
        std::thread::sleep(EVERY);
        if !host.shows_dial(DialControl::Media) {
            continue;
        }
        let now = track().filter(|t| !t.title.is_empty());
        last = now.map(|track| {
            let same = last.take().filter(|l| (&l.track.title, &l.track.artist, &l.track.art) == (&track.title, &track.artist, &track.art));
            if same.is_none() {
                tries = 0;
                // Show the title at once: a cover from the web can take a while.
                host.set_media(Some(Media { track: track.clone(), cover: None }));
            }
            let mut cover = same.and_then(|l| l.cover);
            // Windows can hand out the previous track's cover at first, so it is read again there.
            if tries < COVER_TRIES && (cover.is_none() || cfg!(windows)) {
                tries += 1;
                let new = load_cover(&track).and_then(|b| image::load_from_memory(&b).ok());
                cover = new.map(|i| Arc::new(i.resize_to_fill(144, 144, FilterType::Triangle))).or(cover);
            }
            Media { track, cover }
        });
        host.set_media(last.clone());
    }
}

#[cfg(not(windows))]
fn output(cmd: &str, args: &[&str]) -> Option<Vec<u8>> {
    let o = std::process::Command::new(cmd).args(args).output().ok()?;
    o.status.success().then_some(o.stdout)
}

/// "Playing<US>title<US>artist<US>cover"
#[cfg(not(windows))]
fn parse(s: &str) -> Option<Track> {
    let mut f = s.trim_end_matches('\n').split('\u{1f}').map(|v| v.trim().to_string());
    Some(Track { playing: f.next()?.eq_ignore_ascii_case("playing"), title: f.next()?, artist: f.next()?, art: f.next()? })
}

/// The same player `playerctl play-pause` controls.
#[cfg(not(any(target_os = "macos", windows)))]
fn track() -> Option<Track> {
    let out = output("playerctl", &["metadata", "--format", "{{status}}\u{1f}{{title}}\u{1f}{{artist}}\u{1f}{{mpris:artUrl}}"])?;
    parse(&String::from_utf8_lossy(&out))
}

/// macOS keeps "now playing" private, so ask Spotify and Music, and only while they run (asking would
/// start them). The first time, macOS asks the user to allow it.
#[cfg(target_os = "macos")]
fn track() -> Option<Track> {
    let ask = |app: &str, art: &str| {
        output("pgrep", &["-x", app])?;
        let script = format!(
            "tell application \"{app}\"\nif player state is stopped then return \"\"\nset s to character id 31\n\
             return (player state as text) & s & (name of current track) & s & (artist of current track) & s & {art}\nend tell"
        );
        parse(&String::from_utf8_lossy(&output("osascript", &["-e", &script])?))
    };
    let spotify = ask("Spotify", "(artwork url of current track)");
    if spotify.as_ref().is_some_and(|t| t.playing) {
        return spotify;
    }
    let music = ask("Music", "\"music\"");
    if music.as_ref().is_some_and(|t| t.playing) { music } else { spotify.or(music) }
}

#[cfg(not(windows))]
fn load_cover(t: &Track) -> Option<Vec<u8>> {
    #[cfg(target_os = "macos")]
    if t.art == "music" {
        let file = std::env::temp_dir().join(format!("opendeckos-cover-{}", std::process::id()));
        let script = "on run argv\ntell application \"Music\" to set d to raw data of artwork 1 of current track\n\
                      set f to open for access (POSIX file (item 1 of argv)) with write permission\nset eof f to 0\nwrite d to f\nclose access f\nend run";
        let ok = output("osascript", &["-e", script, file.to_str()?]);
        let bytes = ok.and_then(|_| std::fs::read(&file).ok());
        let _ = std::fs::remove_file(&file);
        return bytes;
    }
    read_url(&t.art)
}

/// A cover given as `file:`, `http(s):` or `data:` URL.
#[cfg(not(windows))]
fn read_url(url: &str) -> Option<Vec<u8>> {
    if let Some(path) = url.strip_prefix("file://") {
        let path = percent_encoding::percent_decode_str(path).decode_utf8().ok()?;
        let meta = std::fs::metadata(&*path).ok()?;
        return (meta.is_file() && meta.len() <= MAX_COVER).then(|| std::fs::read(&*path).ok()).flatten();
    }
    if let Some((head, body)) = url.strip_prefix("data:").and_then(|d| d.split_once(',')) {
        use base64::Engine;
        return head.ends_with(";base64").then(|| base64::engine::general_purpose::STANDARD.decode(body).ok()).flatten();
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return None;
    }
    output("curl", &["-fsSL", "--globoff", "--proto", "=http,https", "--max-time", "8", "--max-filesize", &MAX_COVER.to_string(), "--url", url])
}

#[cfg(windows)]
fn session() -> windows::core::Result<windows::Media::Control::GlobalSystemMediaTransportControlsSession> {
    windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager::RequestAsync()?.get()?.GetCurrentSession()
}

#[cfg(windows)]
fn track() -> Option<Track> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status;
    let s = session().ok()?;
    let p = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
    let playing = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|v| v == Status::Playing);
    Some(Track { title: p.Title().ok()?.to_string(), artist: p.Artist().unwrap_or_default().to_string(), playing, art: String::new() })
}

#[cfg(windows)]
fn load_cover(_: &Track) -> Option<Vec<u8>> {
    let read = || -> windows::core::Result<Vec<u8>> {
        let stream = session()?.TryGetMediaPropertiesAsync()?.get()?.Thumbnail()?.OpenReadAsync()?.get()?;
        let size = stream.Size()?.min(MAX_COVER) as u32;
        let reader = windows::Storage::Streams::DataReader::CreateDataReader(&stream)?;
        let mut bytes = vec![0; reader.LoadAsync(size)?.get()? as usize];
        reader.ReadBytes(&mut bytes)?;
        Ok(bytes)
    };
    read().ok()
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    #[test]
    fn parses_track() {
        let t = parse("Playing\u{1f}봄날\u{1f}BTS\u{1f}file:///a%20b.png\n").unwrap();
        assert_eq!((t.title.as_str(), t.artist.as_str(), t.playing, t.art.as_str()), ("봄날", "BTS", true, "file:///a%20b.png"));
        assert!(!parse("Paused\u{1f}x\u{1f}\u{1f}").unwrap().playing);
        assert_eq!(parse("\n"), None);
    }
    #[test]
    fn reads_cover_urls() {
        let f = std::env::temp_dir().join(format!("opendeckos cover test {}", std::process::id()));
        std::fs::write(&f, b"abc").unwrap();
        let url = format!("file://{}", f.to_str().unwrap().replace(' ', "%20"));
        assert_eq!(read_url(&url).as_deref(), Some(&b"abc"[..]));
        std::fs::remove_file(&f).unwrap();
        assert_eq!(read_url("data:image/png;base64,YWJj").as_deref(), Some(&b"abc"[..]));
        assert_eq!((read_url(&url), read_url("file:///dev/zero"), read_url("-o/tmp/x"), read_url("")), (None, None, None, None));
    }
}
