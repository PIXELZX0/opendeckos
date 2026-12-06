//! Keyboard shortcut parsing (portable, tested) and sending (macOS/Windows via enigo).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Ctrl,
    Shift,
    Alt,
    /// Command on macOS, Windows key on Windows.
    Meta,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    Char(char),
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
    PlayPause,
    NextTrack,
    PrevTrack,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotKey {
    pub mods: Vec<Modifier>,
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
        let m = match t.as_str() {
            "ctrl" | "control" => Some(Modifier::Ctrl),
            "shift" => Some(Modifier::Shift),
            "alt" | "option" | "opt" => Some(Modifier::Alt),
            "cmd" | "command" | "meta" | "win" | "super" => Some(Modifier::Meta),
            _ => None,
        };
        if let Some(m) = m {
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
    Ok(HotKey { mods, key: key.ok_or_else(|| format!("no key in '{s}'"))? })
}

/// Shortcut text for a recorded key press, e.g. (ctrl, alt, shift, meta, "4") -> "cmd+shift+4".
/// `key` is the unshifted key name as UI toolkits report it ("a", "f5", "enter", "pageup", "-").
/// Fails for keys a hotkey cannot send, or a bare modifier.
pub fn record(ctrl: bool, alt: bool, shift: bool, meta: bool, key: &str) -> Result<String, String> {
    let key = key.trim().to_ascii_lowercase();
    if key.is_empty() || matches!(key.as_str(), "control" | "ctrl" | "alt" | "option" | "shift" | "cmd" | "command" | "meta" | "platform" | "fn" | "function") {
        return Err("press a key together with the modifiers".into());
    }
    let key = match key.as_str() {
        "arrowup" => "up",
        "arrowdown" => "down",
        "arrowleft" => "left",
        "arrowright" => "right",
        " " => "space",
        "+" => return Err("'+' cannot be used in a shortcut".into()),
        k => k,
    };
    let mut parts = vec![];
    for (on, name) in [(ctrl, "ctrl"), (alt, "alt"), (shift, "shift"), (meta, "cmd")] {
        if on {
            parts.push(name);
        }
    }
    parts.push(key);
    let text = parts.join("+");
    parse(&text)?;
    Ok(text)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn send(hk: &HotKey) -> anyhow::Result<()> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    let mut e = Enigo::new(&Settings::default()).map_err(|err| match err {
        #[cfg(target_os = "macos")]
        enigo::NewConError::NoPermission => anyhow::anyhow!(
            "sending shortcuts needs Accessibility permission: System Settings > Privacy & Security > Accessibility"
        ),
        other => anyhow::anyhow!("{other}"),
    })?;
    let mod_key = |m: &Modifier| match m {
        Modifier::Ctrl => Key::Control,
        Modifier::Shift => Key::Shift,
        Modifier::Alt => Key::Alt,
        Modifier::Meta => Key::Meta,
    };
    let key = match &hk.key {
        Named::Char(c) => char_key(*c),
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
        Named::PlayPause => Key::MediaPlayPause,
        Named::NextTrack => Key::MediaNextTrack,
        Named::PrevTrack => Key::MediaPrevTrack,
    };
    for m in &hk.mods {
        e.key(mod_key(m), Direction::Press)?;
    }
    let res = e.key(key, Direction::Click);
    for m in hk.mods.iter().rev() {
        let _ = e.key(mod_key(m), Direction::Release);
    }
    res?;
    Ok(())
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

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn send(_: &HotKey) -> anyhow::Result<()> {
    anyhow::bail!("hotkey actions are supported on macOS and Windows only")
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
        assert_eq!(h.mods, vec![Modifier::Meta, Modifier::Shift]);
        assert_eq!(h.key, Named::Char('4'));
        assert_eq!(parse("ctrl+F5").unwrap().key, Named::F(5));
        assert_eq!(parse("alt+pagedown").unwrap().key, Named::PageDown);
        assert_eq!(parse("f20").unwrap().key, Named::F(20));
        assert_eq!(parse("volumeup").unwrap().key, Named::VolumeUp);
    }
    #[test]
    fn records() {
        assert_eq!(record(false, false, true, true, "4").unwrap(), "shift+cmd+4");
        assert_eq!(record(true, true, false, false, "Delete").unwrap(), "ctrl+alt+delete");
        assert_eq!(record(false, false, false, false, "f13").unwrap(), "f13");
        assert_eq!(record(false, false, false, false, "ArrowLeft").unwrap(), "left");
        assert!(record(false, false, true, false, "shift").is_err());
        assert!(record(false, false, false, false, "capslock").is_err());
    }
    #[test]
    fn rejects() {
        for bad in ["", "ctrl+", "ctrl", "a+b", "f21", "ctrl+foo"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
