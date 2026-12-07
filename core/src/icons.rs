//! Default key pictures: website favicons, application icons and media-key glyphs.
//! Used when a key has no picture of its own. Network/app lookups run in the background
//! and are cached on disk; `Host::auto_icon` asks again once they are done.
use crate::profile::{Action, DiscordControl};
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

const MEDIA: [(&str, &str); 6] = [
    ("playpause", r#"<path d="M14 12v24l17-12z"/><rect x="33" y="12" width="5" height="24"/><rect x="41" y="12" width="5" height="24"/>"#),
    ("nexttrack", r#"<path d="M8 12v24l15-12zM23 12v24l15-12z"/><rect x="38" y="12" width="4" height="24"/>"#),
    ("prevtrack", r#"<path d="M40 12v24L25 24zM25 12v24L10 24z"/><rect x="6" y="12" width="4" height="24"/>"#),
    ("volumeup", r#"<path d="M6 18h8l10-8v28l-10-8H6z"/><path d="M30 17a10 10 0 0 1 0 14M35 12a17 17 0 0 1 0 24" fill="none" stroke="white" stroke-width="3"/>"#),
    ("volumedown", r#"<path d="M6 18h8l10-8v28l-10-8H6z"/><path d="M30 17a10 10 0 0 1 0 14" fill="none" stroke="white" stroke-width="3"/>"#),
    ("mute", r#"<path d="M6 18h8l10-8v28l-10-8H6z"/><path d="M30 18l12 12M42 18L30 30" stroke="white" stroke-width="3"/>"#),
];

const S: &str = r#"fill="none" stroke="white" stroke-width="3.5" stroke-linecap="round" stroke-linejoin="round""#;

/// Tile colours (top, bottom of the gradient) per built-in action, Stream Deck style:
/// one colour per kind of action so keys are told apart at a glance.
pub fn tile(a: &Action) -> Option<(u32, u32)> {
    Some(match a {
        Action::OpenUrl { .. } => (0x3d8bfd, 0x1a56c4),
        Action::OpenApp { .. } => (0x8b6cf0, 0x5536c4),
        Action::Hotkey { keys } if glyph(keys).is_some() => (0xf0567f, 0xb8264f),
        Action::Hotkey { .. } => (0x5b6b80, 0x323c4a),
        Action::Run { .. } => (0x3a3f47, 0x15181d),
        Action::Page { .. } | Action::NextPage | Action::PrevPage | Action::PageIndicator => (0x22b8a0, 0x0f7a68),
        Action::SwitchProfile { .. } => (0x4f7bd9, 0x2a4c9c),
        Action::Discord { .. } => (0x5865f2, 0x3c45c4),
        Action::Clock => (0xf5a524, 0xc96d0a),
        Action::Date => (0xf06b3c, 0xc23d14),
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
                r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}" fill="white"><defs><linearGradient id="g" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#{top:06x}"/><stop offset="1" stop-color="#{bottom:06x}"/></linearGradient><radialGradient id="h" cx=".5" cy="0" r="1"><stop offset="0" stop-color="white" stop-opacity=".22"/><stop offset=".6" stop-color="white" stop-opacity="0"/></radialGradient></defs><rect x="{x}" y="{y}" width="{w}" height="{w}" fill="url(#g)"/><rect x="{x}" y="{y}" width="{w}" height="{w}" fill="url(#h)"/>{body}</svg>"##
            );
            crate::render::render_svg(svg.as_bytes())
        }
    }
}

/// Glyph of a built-in action, also its fallback while a favicon/app icon loads or when there is none.
pub fn builtin(a: &Action) -> Option<String> {
    let body = match a {
        Action::OpenUrl { .. } => format!(r#"<g {S}><circle cx="24" cy="24" r="17"/><ellipse cx="24" cy="24" rx="7" ry="17"/><path d="M7 24h34M10 15h28M10 33h28"/></g>"#),
        Action::OpenApp { .. } => r#"<rect x="8" y="8" width="13" height="13" rx="3"/><rect x="27" y="8" width="13" height="13" rx="3"/><rect x="8" y="27" width="13" height="13" rx="3"/><rect x="27" y="27" width="13" height="13" rx="3"/>"#.into(),
        Action::Hotkey { keys } => match glyph(keys) {
            Some(m) => m.into(),
            None => format!(r#"<g {S}><rect x="4" y="12" width="40" height="26" rx="4"/><path d="M11 20h2M18 20h2M25 20h2M32 20h2M37 20h0M11 26h2M18 26h2M25 26h2M32 26h4M15 32h18"/></g>"#),
        },
        Action::Run { .. } => format!(r#"<g {S}><rect x="4" y="8" width="40" height="32" rx="4"/><path d="M12 18l7 6-7 6M23 31h12"/></g>"#),
        Action::Page { .. } => format!(r#"<g {S}><rect x="14" y="6" width="26" height="30" rx="3"/><path d="M8 13v26a3 3 0 0 0 3 3h21"/></g>"#),
        Action::NextPage => r#"<path d="M8 24h30M27 13l11 11-11 11" fill="none" stroke="white" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>"#.into(),
        Action::PrevPage => r#"<path d="M40 24H10M21 13L10 24l11 11" fill="none" stroke="white" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>"#.into(),
        Action::PageIndicator => r#"<circle cx="12" cy="24" r="4"/><circle cx="24" cy="24" r="4" opacity=".45"/><circle cx="36" cy="24" r="4" opacity=".45"/>"#.into(),
        Action::SwitchProfile { .. } => format!(r#"<g {S}><rect x="5" y="9" width="22" height="22" rx="4"/><rect x="21" y="17" width="22" height="22" rx="4"/><path d="M30 6l5 3-5 3M12 42l-5-3 5-3"/></g>"#),
        Action::Discord { control: DiscordControl::Deafen, .. } => format!(r#"<g {S}><path d="M8 32v-6a16 16 0 0 1 32 0v6"/><rect x="6" y="28" width="8" height="13" rx="3"/><rect x="34" y="28" width="8" height="13" rx="3"/></g>"#),
        Action::Discord { control, .. } => {
            let waves = if *control == DiscordControl::PushToTalk { "M40 14a10 10 0 0 1 0 12M8 14a10 10 0 0 0 0 12" } else { "" };
            format!(r#"<g {S}><rect x="18" y="5" width="12" height="22" rx="6"/><path d="M12 21a12 12 0 0 0 24 0M24 33v8M17 42h14{waves}"/></g>"#)
        }
        Action::Clock => format!(r#"<g {S}><circle cx="24" cy="24" r="17"/><path d="M24 13v11l8 5"/></g>"#),
        Action::Date => format!(r#"<g {S}><rect x="7" y="10" width="34" height="30" rx="4"/><path d="M7 19h34M16 6v8M32 6v8"/></g><rect x="14" y="25" width="6" height="6" rx="1"/>"#),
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
        for (_, g) in MEDIA {
            assert!(glyph_image(g, false).is_some());
        }
        for a in [Action::OpenUrl { url: String::new() }, Action::Run { command: String::new() }, Action::NextPage, Action::Clock, Action::Date, Action::Hotkey { keys: "cmd+c".into() }] {
            assert!(glyph_image(&builtin(&a).unwrap(), true).is_some());
            let t = action_image(&a, true, true).unwrap().to_rgba8();
            assert_eq!(t.get_pixel(0, 0).0[3], 255, "tile is opaque");
        }
        assert_eq!(padded(DynamicImage::new_rgba8(30, 30)).width(), 40);
    }
}
