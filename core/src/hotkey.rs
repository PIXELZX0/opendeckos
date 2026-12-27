//! Keyboard shortcut parsing (portable, tested) and sending (macOS/Windows via enigo).

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    /// Command on macOS, Windows key on Windows.
    Meta,
}

/// Which physical key of a modifier pair: "alt" is Either, "lalt"/"ralt" Left/Right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Either,
    Left,
    Right,
}

/// A modifier as written in a shortcut: "ctrl", "ralt", "lshift", "rcmd"...
pub type Mod = (Modifier, Side);

fn parse_mod(t: &str) -> Option<Mod> {
    let base = |b: &str| match b {
        "ctrl" | "control" => Some(Modifier::Ctrl),
        "shift" => Some(Modifier::Shift),
        "alt" | "option" | "opt" => Some(Modifier::Alt),
        "cmd" | "command" | "meta" | "win" | "super" => Some(Modifier::Meta),
        _ => None,
    };
    [("", Side::Either), ("left", Side::Left), ("l", Side::Left), ("right", Side::Right), ("r", Side::Right)]
        .into_iter()
        .find_map(|(p, side)| base(t.strip_prefix(p)?).map(|m| (m, side)))
}

/// Shortcut text of a modifier, e.g. (Alt, Right) -> "ralt".
pub fn mod_name((m, side): Mod) -> String {
    let side = match side {
        Side::Either => "",
        Side::Left => "l",
        Side::Right => "r",
    };
    let m = match m {
        Modifier::Ctrl => "ctrl",
        Modifier::Alt => "alt",
        Modifier::Shift => "shift",
        Modifier::Meta => "cmd",
    };
    format!("{side}{m}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    Char(char),
    /// A modifier pressed on its own, e.g. "ralt" (Korean keyboards: Han/Eng).
    Mod(Mod),
    F(u8),
    Enter,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    VolumeUp,
    VolumeDown,
    Mute,
    /// Brightness of the computer's screen.
    BrightnessUp,
    BrightnessDown,
    PlayPause,
    NextTrack,
    PrevTrack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotKey {
    pub mods: Vec<Mod>,
    pub key: Named,
}

pub fn parse(s: &str) -> Result<HotKey, String> {
    let mut mods = vec![];
    let mut key = None;
    for raw in s.split('+') {
        let t = raw.trim().to_ascii_lowercase();
        if t.is_empty() {
            return Err(format!("empty key in '{s}'"));
        }
        if let Some(m) = parse_mod(&t) {
            if !mods.contains(&m) {
                mods.push(m);
            }
            continue;
        }
        let named = match t.as_str() {
            "enter" | "return" => Named::Enter,
            "esc" | "escape" => Named::Escape,
            "tab" => Named::Tab,
            "space" => Named::Space,
            "backspace" => Named::Backspace,
            "delete" | "del" => Named::Delete,
            "up" => Named::Up,
            "down" => Named::Down,
            "left" => Named::Left,
            "right" => Named::Right,
            "home" => Named::Home,
            "end" => Named::End,
            "pageup" => Named::PageUp,
            "pagedown" => Named::PageDown,
            "volumeup" | "volup" => Named::VolumeUp,
            "volumedown" | "voldown" => Named::VolumeDown,
            "mute" => Named::Mute,
            "brightnessup" => Named::BrightnessUp,
            "brightnessdown" => Named::BrightnessDown,
            "playpause" | "play" => Named::PlayPause,
            "nexttrack" | "next" => Named::NextTrack,
            "prevtrack" | "prev" | "previous" => Named::PrevTrack,
            f if f.starts_with('f') && f.len() > 1 && f[1..].chars().all(|c| c.is_ascii_digit()) => {
                let n: u8 = f[1..].parse().map_err(|_| format!("bad function key '{t}'"))?;
                if !(1..=20).contains(&n) {
                    return Err(format!("function key out of range: {t}"));
                }
                Named::F(n)
            }
            c if c.chars().count() == 1 => Named::Char(c.chars().next().unwrap()),
            _ => return Err(format!("unknown key '{t}'")),
        };
        if key.replace(named).is_some() {
            return Err(format!("more than one non-modifier key in '{s}'"));
        }
    }
    // Only modifiers: the last one is the key, e.g. "ralt" or "ctrl+lshift".
    let key = match key {
        Some(k) => k,
        None => Named::Mod(mods.pop().ok_or_else(|| format!("no key in '{s}'"))?),
    };
    Ok(HotKey { mods, key })
}

/// Shortcut text for a recorded key press, e.g. ([(Meta, Either), (Shift, Left)], "4") -> "lshift+cmd+4".
/// `key` is the unshifted key name as UI toolkits report it ("a", "f5", "enter", "pageup", "-"),
/// or empty when modifiers alone were pressed and released ("ralt").
pub fn record(mods: &[Mod], key: &str) -> Result<String, String> {
    let key = key.trim().to_ascii_lowercase();
    let key = match key.as_str() {
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        " " => "space",
        "+" => return Err("'+' cannot be used in a shortcut".into()),
        k => k,
    };
    let mut mods = mods.to_vec();
    mods.sort();
    mods.dedup();
    let mut parts: Vec<String> = mods.into_iter().map(mod_name).collect();
    if !key.is_empty() {
        parts.push(key.into());
    }
    if parts.is_empty() {
        return Err("press a key".into());
    }
    let text = parts.join("+");
    parse(&text)?;
    Ok(text)
}

/// What to do with a shortcut: press and hold it, let go of it, or both (a tap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Down,
    Up,
    Click,
}

/// Tap the shortcut.
pub fn send(hk: &HotKey) -> anyhow::Result<()> {
    send_phase(hk, Phase::Click)
}

impl HotKey {
    /// Media keys act once; holding them means nothing.
    pub fn is_media(&self) -> bool {
        matches!(self.key, Named::VolumeUp | Named::VolumeDown | Named::Mute | Named::BrightnessUp | Named::BrightnessDown | Named::PlayPause | Named::NextTrack | Named::PrevTrack)
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn send_phase(hk: &HotKey, phase: Phase) -> anyhow::Result<()> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    // Windows has no brightness key to send.
    #[cfg(target_os = "windows")]
    if let Named::BrightnessUp | Named::BrightnessDown = hk.key {
        return crate::screen::key(hk.key == Named::BrightnessUp, phase);
    }
    // A held shortcut must outlive this Enigo: by default dropping it lets go of every key it pressed.
    let settings = Settings { release_keys_when_dropped: phase != Phase::Down, ..Settings::default() };
    let mut e = Enigo::new(&settings).map_err(|err| match err {
        #[cfg(target_os = "macos")]
        enigo::NewConError::NoPermission => anyhow::anyhow!(
            "sending shortcuts needs Accessibility permission: System Settings > Privacy & Security > Accessibility"
        ),
        other => anyhow::anyhow!("{other}"),
    })?;
    let key = match &hk.key {
        Named::Char(c) => char_key(*c),
        Named::Mod(m) => mod_key(m),
        Named::F(n) => [
            Key::F1, Key::F2, Key::F3, Key::F4, Key::F5, Key::F6, Key::F7, Key::F8, Key::F9, Key::F10,
            Key::F11, Key::F12, Key::F13, Key::F14, Key::F15, Key::F16, Key::F17, Key::F18, Key::F19, Key::F20,
        ][(*n as usize).clamp(1, 20) - 1],
        Named::Enter => Key::Return,
        Named::Escape => Key::Escape,
        Named::Tab => Key::Tab,
        Named::Space => Key::Space,
        Named::Backspace => Key::Backspace,
        Named::Delete => Key::Delete,
        Named::Up => Key::UpArrow,
        Named::Down => Key::DownArrow,
        Named::Left => Key::LeftArrow,
        Named::Right => Key::RightArrow,
        Named::Home => Key::Home,
        Named::End => Key::End,
        Named::PageUp => Key::PageUp,
        Named::PageDown => Key::PageDown,
        Named::VolumeUp => Key::VolumeUp,
        Named::VolumeDown => Key::VolumeDown,
        Named::Mute => Key::VolumeMute,
        #[cfg(target_os = "macos")]
        Named::BrightnessUp => Key::BrightnessUp,
        #[cfg(target_os = "macos")]
        Named::BrightnessDown => Key::BrightnessDown,
        #[cfg(target_os = "windows")]
        Named::BrightnessUp | Named::BrightnessDown => unreachable!("handled above"),
        Named::PlayPause => Key::MediaPlayPause,
        Named::NextTrack => Key::MediaNextTrack,
        Named::PrevTrack => Key::MediaPrevTrack,
    };
    let phase = match phase {
        Phase::Down if hk.is_media() => Phase::Click,
        Phase::Up if hk.is_media() => return Ok(()),
        p => p,
    };
    if phase != Phase::Up {
        for m in &hk.mods {
            e.key(mod_key(m), Direction::Press)?;
        }
    }
    let res = match phase {
        Phase::Down => e.key(key, Direction::Press),
        Phase::Up => e.key(key, Direction::Release),
        Phase::Click => e.key(key, Direction::Click),
    };
    if phase != Phase::Down {
        for m in hk.mods.iter().rev() {
            let _ = e.key(mod_key(m), Direction::Release);
        }
    }
    res?;
    Ok(())
}

#[cfg(target_os = "macos")]
fn mod_key(&(m, side): &Mod) -> enigo::Key {
    use enigo::Key;
    let right = side == Side::Right;
    match m {
        Modifier::Ctrl if right => Key::RControl,
        Modifier::Ctrl => Key::Control,
        Modifier::Shift if right => Key::RShift,
        Modifier::Shift => Key::Shift,
        Modifier::Alt if right => Key::ROption,
        Modifier::Alt => Key::Alt,
        Modifier::Meta if right => Key::RCommand,
        Modifier::Meta => Key::Meta,
    }
}

#[cfg(target_os = "windows")]
fn mod_key(&(m, side): &Mod) -> enigo::Key {
    use enigo::Key;
    match (m, side) {
        (Modifier::Ctrl, Side::Either) => Key::Control,
        (Modifier::Ctrl, Side::Left) => Key::LControl,
        (Modifier::Ctrl, Side::Right) => Key::RControl,
        (Modifier::Shift, Side::Either) => Key::Shift,
        (Modifier::Shift, Side::Left) => Key::LShift,
        (Modifier::Shift, Side::Right) => Key::RShift,
        (Modifier::Alt, Side::Either) => Key::Alt,
        (Modifier::Alt, Side::Left) => Key::LMenu,
        (Modifier::Alt, Side::Right) => Key::RMenu,
        (Modifier::Meta, Side::Either) => Key::Meta,
        (Modifier::Meta, Side::Left) => Key::LWin,
        (Modifier::Meta, Side::Right) => Key::RWin,
    }
}

/// macOS: letters, digits and punctuation go by their US-layout key position, so shortcuts
/// still work while a non-Latin input source (e.g. Korean) is active. Shortcut matching on
/// macOS uses the key position for these anyway.
#[cfg(target_os = "macos")]
fn char_key(c: char) -> enigo::Key {
    const ANSI: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.";
    match ANSI.chars().position(|a| a == c.to_ascii_lowercase()) {
        Some(code) if c != '\0' => enigo::Key::Other(code as u32),
        _ if c == '`' => enigo::Key::Other(50),
        _ => enigo::Key::Unicode(c),
    }
}

#[cfg(target_os = "windows")]
fn char_key(c: char) -> enigo::Key {
    enigo::Key::Unicode(c)
}

/// Linux: no key injection, but the media, volume and brightness keys work through command line tools.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn send_phase(hk: &HotKey, phase: Phase) -> anyhow::Result<()> {
    if let Named::BrightnessUp | Named::BrightnessDown = hk.key {
        return crate::screen::key(hk.key == Named::BrightnessUp, phase);
    }
    let tools = media_commands(&hk.key)
        .ok_or_else(|| anyhow::anyhow!("on Linux only the media, volume and brightness keys (playpause, nexttrack, prevtrack, volumeup, volumedown, mute, brightnessup, brightnessdown) can be sent"))?;
    if phase == Phase::Up {
        return Ok(());
    }
    for cmd in tools.iter() {
        let mut parts = cmd.split(' ');
        let ran = std::process::Command::new(parts.next().unwrap_or_default()).args(parts).output();
        if ran.is_ok_and(|o| o.status.success()) {
            return Ok(());
        }
    }
    anyhow::ensure!(tools.len() > 1, "media keys need playerctl and a running player");
    anyhow::bail!("changing the volume needs wpctl (PipeWire), pactl (PulseAudio) or amixer (ALSA)")
}

/// Commands that do a media key's job, best first. Volume: PipeWire, PulseAudio, plain ALSA.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn media_commands(key: &Named) -> Option<&'static [&'static str]> {
    Some(match key {
        Named::VolumeUp => &["wpctl set-volume -l 1.0 @DEFAULT_AUDIO_SINK@ 5%+", "pactl set-sink-volume @DEFAULT_SINK@ +5%", "amixer -q set Master 5%+"],
        Named::VolumeDown => &["wpctl set-volume @DEFAULT_AUDIO_SINK@ 5%-", "pactl set-sink-volume @DEFAULT_SINK@ -5%", "amixer -q set Master 5%-"],
        Named::Mute => &["wpctl set-mute @DEFAULT_AUDIO_SINK@ toggle", "pactl set-sink-mute @DEFAULT_SINK@ toggle", "amixer -q set Master toggle"],
        Named::PlayPause => &["playerctl play-pause"],
        Named::NextTrack => &["playerctl next"],
        Named::PrevTrack => &["playerctl previous"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn ansi_positions() {
        // kVK_ANSI_* values from Carbon's Events.h.
        for (c, code) in [('a', 0), ('s', 1), ('z', 6), ('c', 8), ('v', 9), ('b', 11), ('q', 12), ('t', 17), ('1', 18), ('5', 23), ('=', 24), ('0', 29), ('o', 31), ('p', 35), ('l', 37), ('\'', 39), (';', 41), ('\\', 42), (',', 43), ('/', 44), ('n', 45), ('m', 46), ('.', 47), ('`', 50), ('C', 8)] {
            assert_eq!(char_key(c), enigo::Key::Other(code), "{c}");
        }
        assert_eq!(char_key('한'), enigo::Key::Unicode('한'));
    }
    #[test]
    fn parses() {
        let h = parse("Cmd+Shift+4").unwrap();
        assert_eq!(h.mods, vec![(Modifier::Meta, Side::Either), (Modifier::Shift, Side::Either)]);
        assert_eq!(h.key, Named::Char('4'));
        assert_eq!(parse("ctrl+F5").unwrap().key, Named::F(5));
        assert_eq!(parse("alt+pagedown").unwrap().key, Named::PageDown);
        assert_eq!(parse("f20").unwrap().key, Named::F(20));
        assert_eq!(parse("volumeup").unwrap().key, Named::VolumeUp);
        assert_eq!(parse("BrightnessDown").unwrap().key, Named::BrightnessDown);
        assert_eq!(parse("left").unwrap().key, Named::Left);
        assert_eq!(parse("return").unwrap().key, Named::Enter);
        assert_eq!(parse("ralt").unwrap().key, Named::Mod((Modifier::Alt, Side::Right)));
        assert_eq!(parse("RightAlt").unwrap().key, Named::Mod((Modifier::Alt, Side::Right)));
        assert_eq!(parse("ctrl").unwrap().key, Named::Mod((Modifier::Ctrl, Side::Either)));
        let h = parse("lctrl+ralt+a").unwrap();
        assert_eq!(h.mods, vec![(Modifier::Ctrl, Side::Left), (Modifier::Alt, Side::Right)]);
        assert_eq!(h.key, Named::Char('a'));
    }
    #[test]
    fn records() {
        use Modifier::*;
        use Side::*;
        assert_eq!(record(&[(Shift, Either), (Meta, Either)], "4").unwrap(), "shift+cmd+4");
        assert_eq!(record(&[(Ctrl, Either), (Alt, Either)], "Delete").unwrap(), "ctrl+alt+delete");
        assert_eq!(record(&[(Alt, Left)], "a").unwrap(), "lalt+a");
        assert_eq!(record(&[(Alt, Right)], "").unwrap(), "ralt");
        assert_eq!(record(&[(Alt, Right), (Ctrl, Left)], "").unwrap(), "lctrl+ralt");
        assert_eq!(record(&[], "escape").unwrap(), "escape");
        assert_eq!(record(&[], "f13").unwrap(), "f13");
        assert_eq!(record(&[], "ArrowLeft").unwrap(), "left");
        assert!(record(&[], "").is_err());
        assert!(record(&[], "capslock").is_err());
    }
    #[test]
    fn rejects() {
        for bad in ["", "ctrl+", "a+b", "f21", "ctrl+foo", "lfoo"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
