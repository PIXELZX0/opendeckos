//! Default key pictures: website favicons, application icons and media-key glyphs.
//! Used when a key has no picture of its own. Network/app lookups run in the background
//! and are cached on disk; `Host::auto_icon` asks again once they are done.
use crate::profile::{Action, DialControl, DiscordControl};
use image::DynamicImage;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Where a key's default picture comes from.
#[derive(Debug, PartialEq)]
pub enum Source {
    /// Favicon of this host name.
    Site(String),
    /// Icon of an installed application (name or path).
    App(String),
}

pub fn source(a: &Action) -> Option<Source> {
    match a {
        Action::OpenUrl { url } => site(url).map(Source::Site),
        Action::OpenApp { app } if !app.trim().is_empty() => Some(Source::App(app.trim().to_string())),
        _ => None,
    }
}

/// "https://www.example.com:8080/x" -> "www.example.com".
fn site(url: &str) -> Option<String> {
    let rest = url.trim().split_once("://")?.1;
    let host = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty() && host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')).then(|| host.to_ascii_lowercase())
}

/// Speaker body shared by the volume glyphs.
macro_rules! speaker {
    ($rest:literal) => {
        concat!(r#"<g stroke="white" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><path d="M7 19h7l9-8v26l-9-8H7z"/><path fill="none" d=""#, $rest, r#""/></g>"#)
    };
}

/// Monitor with a sun on it, shared by the screen brightness glyphs.
macro_rules! screen {
    ($rest:literal) => {
        concat!(r#"<circle cx="16" cy="21" r="3.5"/><g fill="none" stroke="white" stroke-width="3" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="6" width="42" height="30" rx="4"/><path d="M16 42h16"/><path stroke-width="2" d="M16 13.5v1M16 27.5v1M8.5 21h1M22.5 21h1M10.7 15.7l.7.7M20.6 25.6l.7.7M10.7 26.3l.7-.7M20.6 16.4l.7-.7"/><path d=""#, $rest, r#""/></g>"#)
    };
}

const MEDIA: [(&str, &str); 8] = [
    ("playpause", r#"<g stroke="white" stroke-width="3" stroke-linejoin="round"><path d="M8 13v22l16-11z"/></g><rect x="30" y="11.5" width="5" height="25" rx="2.5"/><rect x="39" y="11.5" width="5" height="25" rx="2.5"/>"#),
    ("nexttrack", r#"<g stroke="white" stroke-width="3" stroke-linejoin="round"><path d="M12 12v24l18-12z"/></g><rect x="34" y="10.5" width="5" height="27" rx="2.5"/>"#),
    ("prevtrack", r#"<g stroke="white" stroke-width="3" stroke-linejoin="round"><path d="M36 12v24L18 24z"/></g><rect x="9" y="10.5" width="5" height="27" rx="2.5"/>"#),
    ("volumeup", speaker!("M31 24h12M37 18v12")),
    ("volumedown", speaker!("M31 24h12")),
    ("mute", speaker!("M32 19l10 10M42 19L32 29")),
    ("brightnessup", screen!("M28 21h10M33 16v10")),
    ("brightnessdown", screen!("M28 21h10")),
];

/// Outline style shared by every other glyph.
const S: &str = r#"fill="none" stroke="white" stroke-width="3" stroke-linecap="round" stroke-linejoin="round""#;

/// Tile colours (top, bottom of the gradient) per built-in action: one muted colour per
/// kind of action, so keys are told apart at a glance and white glyphs and titles stay readable.
pub fn tile(a: &Action) -> Option<(u32, u32)> {
    Some(match a {
        Action::OpenUrl { .. } => (0x2f6fd0, 0x2559ab),
        Action::OpenApp { .. } => (0x7453c4, 0x5d40a3),
        Action::Hotkey { keys } if glyph(keys).is_some() => (0xc43d62, 0xa12f4f),
        Action::Hotkey { .. } => (0x4d5a6b, 0x3c4754),
        Action::Run { .. } => (0x2f343b, 0x22262b),
        Action::Page { .. } | Action::NextPage | Action::PrevPage | Action::PageIndicator => (0x168472, 0x106a5b),
        Action::SwitchProfile { .. } => (0x2b7a96, 0x20627a),
        Action::Discord { .. } => (0x5865f2, 0x4752c4),
        Action::Brightness { .. } => (0x9a7d12, 0x7c640c),
        Action::Dial { control, .. } => match control {
            DialControl::Volume | DialControl::ScreenBrightness | DialControl::Media => (0xc43d62, 0xa12f4f),
            DialControl::DeckBrightness => (0x9a7d12, 0x7c640c),
            DialControl::Pages => (0x168472, 0x106a5b),
            DialControl::Keys => (0x4d5a6b, 0x3c4754),
        },
        Action::Clock => (0xb8720f, 0x985c08),
        Action::Date => (0xc05230, 0x9e4124),
        _ => return None,
    })
}

/// A built-in action's key picture: glyph on its colour tile (`tiled`), or the bare glyph.
pub fn action_image(a: &Action, raised: bool, tiled: bool) -> Option<DynamicImage> {
    let body = builtin(a)?;
    match tile(a).filter(|_| tiled) {
        None => glyph_image(&body, raised),
        Some((top, bottom)) => {
            let (vb, x, w) = if raised { ("-18 -10 84 84", -18, 84) } else { ("-12 -12 72 72", -12, 72) };
            let y = if raised { -10 } else { -12 };
            let svg = format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" fill="white"><defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#{top:06x}"/><stop offset="1" stop-color="#{bottom:06x}"/></linearGradient></defs><rect x="{x}" y="{y}" width="{w}" height="{w}" fill="url(#g)"/>{body}</svg>"##
            );
            crate::render::render_svg(svg.as_bytes())
        }
    }
}

/// Glyph of a built-in action, also its fallback while a favicon/app icon loads or when there is none.
pub fn builtin(a: &Action) -> Option<String> {
    let body = match a {
        Action::OpenUrl { .. } => format!(r#"<g {S}><circle cx="24" cy="24" r="17"/><ellipse cx="24" cy="24" rx="7.5" ry="17"/><path d="M7 24h34"/></g>"#),
        Action::OpenApp { .. } => format!(r#"<g {S}><rect x="8" y="8" width="13" height="13" rx="3.5"/><rect x="27" y="8" width="13" height="13" rx="3.5"/><rect x="8" y="27" width="13" height="13" rx="3.5"/><path d="M33.5 27.5v12M27.5 33.5h12"/></g>"#),
        Action::Hotkey { keys } => match glyph(keys) {
            Some(m) => m.into(),
            None => format!(r#"<g {S}><rect x="4" y="11" width="40" height="26" rx="5"/><path d="M12 19h.01M20 19h.01M28 19h.01M36 19h.01M12 29h.01M19 29h10M36 29h.01"/></g>"#),
        },
        Action::Run { .. } => format!(r#"<g {S}><rect x="5" y="8" width="38" height="32" rx="5"/><path d="M13 18l6 6-6 6M24 30h10"/></g>"#),
        Action::Page { .. } => format!(r#"<g {S}><rect x="15" y="6" width="25" height="29" rx="4"/><path d="M8 14v23a5 5 0 0 0 5 5h19"/></g>"#),
        Action::NextPage => format!(r#"<g {S}><path d="M9 24h30M27 12l12 12-12 12"/></g>"#),
        Action::PrevPage => format!(r#"<g {S}><path d="M39 24H9M21 12L9 24l12 12"/></g>"#),
        Action::PageIndicator => r#"<rect x="6" y="19.5" width="18" height="9" rx="4.5"/><circle cx="32" cy="24" r="4" opacity=".5"/><circle cx="42" cy="24" r="4" opacity=".5"/>"#.into(),
        Action::SwitchProfile { .. } => format!(r#"<g {S}><path d="M9 16h30M32 9l7 7-7 7M39 32H9M16 25l-7 7 7 7"/></g>"#),
        Action::Discord { control, .. } => match control {
            DiscordControl::Deafen => format!(r#"<g {S}><path d="M8 31v-6a16 16 0 0 1 32 0v6"/><rect x="7" y="28" width="8" height="13" rx="3.5"/><rect x="33" y="28" width="8" height="13" rx="3.5"/></g>"#),
            DiscordControl::PushToTalk => format!(r#"<g {S}><rect x="18" y="6" width="12" height="21" rx="6"/><path d="M12 22a12 12 0 0 0 24 0M24 34v8M18 42h12M6 11a14 14 0 0 0 0 10M42 11a14 14 0 0 1 0 10"/></g>"#),
            _ => format!(r#"<g {S}><rect x="18" y="6" width="12" height="21" rx="6"/><path d="M12 22a12 12 0 0 0 24 0M24 34v8M18 42h12"/></g>"#),
        },
        Action::Brightness { delta } => {
            let sign = if *delta < 0 { "M34 24h11" } else { "M34 24h11M39.5 18.5v11" };
            format!(r#"<g {S}><circle cx="17" cy="24" r="6"/><path d="M17 9v3M17 36v3M2 24h3M6.4 13.4l2.1 2.1M27.6 13.4l-2.1 2.1M6.4 34.6l2.1-2.1M27.6 34.6l-2.1-2.1{sign}"/></g>"#)
        }
        Action::Dial { control, .. } => match control {
            DialControl::Volume => speaker!("M31 18a8 8 0 0 1 0 12M36 12a16 16 0 0 1 0 24").into(),
            DialControl::ScreenBrightness => screen!("M31 27v-5M37 27v-12").into(),
            DialControl::DeckBrightness => format!(r#"<g {S}><circle cx="24" cy="24" r="8"/><path d="M24 5v4M24 39v4M5 24h4M39 24h4M10.6 10.6l2.8 2.8M34.6 34.6l2.8 2.8M10.6 37.4l2.8-2.8M34.6 13.4l2.8-2.8"/></g>"#),
            DialControl::Media => return glyph("playpause").map(Into::into),
            DialControl::Pages => return builtin(&Action::Page { page: 0 }),
            DialControl::Keys => format!(r#"<g {S}><circle cx="24" cy="26" r="11"/><path d="M24 15v7M9 39a20 20 0 0 1-2-22M39 39a20 20 0 0 0 2-22M24 5v.01"/></g>"#),
        },
        Action::Clock => format!(r#"<g {S}><circle cx="24" cy="24" r="17"/><path d="M24 14v10l7 4"/></g>"#),
        Action::Date => format!(r#"<g {S}><rect x="7" y="10" width="34" height="31" rx="5"/><path d="M7 20h34M16 6v8M32 6v8"/></g><rect x="14" y="26" width="8" height="8" rx="2"/>"#),
        _ => return None,
    };
    Some(body)
}

/// Media-key glyph for a hotkey made of one media key (any alias `hotkey::parse` accepts).
fn glyph(keys: &str) -> Option<&'static str> {
    use crate::hotkey::Named::*;
    let hk = crate::hotkey::parse(keys).ok().filter(|h| h.mods.is_empty())?;
    let name = match hk.key {
        PlayPause => "playpause",
        NextTrack => "nexttrack",
        PrevTrack => "prevtrack",
        VolumeUp => "volumeup",
        VolumeDown => "volumedown",
        Mute => "mute",
        BrightnessUp => "brightnessup",
        BrightnessDown => "brightnessdown",
        _ => return None,
    };
    MEDIA.iter().find(|m| m.0 == name).map(|m| m.1)
}

/// Rasterize a 48x48 glyph with a margin; `raised` leaves room for a title underneath.
pub fn glyph_image(body: &str, raised: bool) -> Option<DynamicImage> {
    let vb = if raised { "-18 -10 84 84" } else { "-12 -12 72 72" };
    let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" fill="white">{body}</svg>"#);
    crate::render::render_svg(svg.as_bytes())
}

/// Shrink a picture onto a transparent margin so a title still fits under it.
pub fn padded(img: DynamicImage) -> DynamicImage {
    let side = img.width().max(img.height());
    let canvas = side * 4 / 3;
    let mut out = image::RgbaImage::new(canvas, canvas);
    image::imageops::overlay(&mut out, &img.to_rgba8(), ((canvas - img.width()) / 2) as i64, ((canvas - img.height()) / 2) as i64);
    DynamicImage::ImageRgba8(out)
}

/// Blocking: the cached picture for `src`, fetching it into `dir` first if needed.
pub fn fetch(src: &Source, dir: &Path) -> Option<DynamicImage> {
    let (name, get): (String, fn(&str, &Path) -> bool) = match src {
        Source::Site(h) => (format!("site-{h}.png"), fetch_site),
        Source::App(a) => (format!("app-{}.png", slug(a)), fetch_app),
    };
    let file = dir.join(name);
    if !file.exists() {
        std::fs::create_dir_all(dir).ok()?;
        let key = match src {
            Source::Site(h) | Source::App(h) => h,
        };
        if !get(key, &file) {
            return None;
        }
    }
    crate::render::load_image(&file)
}

fn slug(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// apple-touch-icon (large), else favicon.ico. Uses the system curl (macOS, Windows 10+, Linux).
// ponytail: root-path icons only; parse <link rel=icon> from the page if sites miss these.
fn fetch_site(host: &str, out: &Path) -> bool {
    for path in ["apple-touch-icon.png", "favicon.ico"] {
        let tmp = out.with_extension("dl");
        let ok = Command::new("curl")
            .args(["-fsSL", "--max-time", "8", "--max-filesize", "1000000", "-o"])
            .arg(&tmp)
            .arg(format!("https://{host}/{path}"))
            .status()
            .is_ok_and(|s| s.success());
        // Re-encode as PNG so the cache holds a format we can always read.
        let img = ok.then(|| std::fs::read(&tmp).ok()).flatten().and_then(|b| image::load_from_memory(&b).ok());
        let _ = std::fs::remove_file(&tmp);
        if let Some(img) = img.filter(|i| i.width() >= 16) {
            return img.save_with_format(out, image::ImageFormat::Png).is_ok();
        }
    }
    false
}

/// Path of an application bundle given its name ("Safari") or path.
#[cfg(target_os = "macos")]
pub fn find_app(app: &str) -> Option<PathBuf> {
    let p = PathBuf::from(app);
    if p.is_absolute() {
        return p.exists().then_some(p);
    }
    let name = if app.ends_with(".app") { app.to_string() } else { format!("{app}.app") };
    let home = std::env::var("HOME").unwrap_or_default();
    ["/Applications", "/System/Applications", "/System/Applications/Utilities", "/Applications/Utilities", &format!("{home}/Applications")]
        .iter()
        .map(|d| Path::new(d).join(&name))
        .find(|p| p.exists())
}

#[cfg(target_os = "macos")]
fn fetch_app(app: &str, out: &Path) -> bool {
    let Some(bundle) = find_app(app) else { return false };
    let plist = bundle.join("Contents/Info.plist");
    let read = |k: &str| {
        Command::new("plutil").args(["-extract", k, "raw", "-o", "-"]).arg(&plist).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let Some(mut icon) = read("CFBundleIconFile").or_else(|| read("CFBundleIconName")) else { return false };
    if !icon.ends_with(".icns") {
        icon.push_str(".icns");
    }
    let icns = bundle.join("Contents/Resources").join(icon);
    Command::new("sips").args(["-s", "format", "png", "-Z", "144"]).arg(&icns).arg("--out").arg(out).output().is_ok_and(|o| o.status.success()) && out.exists()
}

// ponytail: app icons on macOS only; Windows needs ExtractIconEx + bitmap conversion.
#[cfg(not(target_os = "macos"))]
fn fetch_app(_: &str, _: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sources() {
        assert_eq!(source(&Action::OpenUrl { url: "https://user@www.GitHub.com:443/x?y".into() }), Some(Source::Site("www.github.com".into())));
        assert_eq!(source(&Action::OpenUrl { url: "mailto:a@b".into() }), None);
        assert_eq!(source(&Action::OpenApp { app: " Safari ".into() }), Some(Source::App("Safari".into())));
        assert_eq!(source(&Action::Hotkey { keys: "VolumeUp".into() }), None);
        assert_eq!(tile(&Action::Hotkey { keys: "VolumeUp".into() }), tile(&Action::Hotkey { keys: "mute".into() }));
        assert_ne!(tile(&Action::Hotkey { keys: "mute".into() }), tile(&Action::Hotkey { keys: "cmd+c".into() }));
    }
    #[test]
    fn glyphs_render() {
        let dial = |control| Action::Dial { control, keys: Default::default() };
        for (_, g) in MEDIA {
            assert!(glyph_image(g, false).is_some());
        }
        for a in [Action::OpenUrl { url: String::new() }, Action::Run { command: String::new() }, Action::NextPage, Action::Brightness { delta: 10 }, Action::Brightness { delta: -10 }, dial(DialControl::Volume), dial(DialControl::ScreenBrightness), dial(DialControl::DeckBrightness), dial(DialControl::Media), dial(DialControl::Pages), dial(DialControl::Keys), Action::Clock, Action::Date, Action::Hotkey { keys: "cmd+c".into() }] {
            assert!(glyph_image(&builtin(&a).unwrap(), true).is_some());
            let t = action_image(&a, true, true).unwrap().to_rgba8();
            assert_eq!(t.get_pixel(0, 0).0[3], 255, "tile is opaque");
        }
        assert_eq!(padded(DynamicImage::new_rgba8(30, 30)).width(), 40);
    }
}
