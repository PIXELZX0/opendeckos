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
            f if f.starts_with('f') && f.len() > 1 && f[1..].chars().all(|c| c.is_ascii_digit()) => {
                let n: u8 = f[1..].parse().map_err(|_| format!("bad function key '{t}'"))?;
                if !(1..=12).contains(&n) {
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

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub fn send(hk: &HotKey) -> anyhow::Result<()> {
    use enigo::{Direction, Enigo, Key, Keyboard, Settings};
    let mut e = Enigo::new(&Settings::default())?;
    let mod_key = |m: &Modifier| match m {
        Modifier::Ctrl => Key::Control,
        Modifier::Shift => Key::Shift,
        Modifier::Alt => Key::Alt,
        Modifier::Meta => Key::Meta,
    };
    let key = match &hk.key {
        Named::Char(c) => Key::Unicode(*c),
        Named::F(n) => match n {
            1 => Key::F1, 2 => Key::F2, 3 => Key::F3, 4 => Key::F4, 5 => Key::F5, 6 => Key::F6,
            7 => Key::F7, 8 => Key::F8, 9 => Key::F9, 10 => Key::F10, 11 => Key::F11, _ => Key::F12,
        },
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

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn send(_: &HotKey) -> anyhow::Result<()> {
    anyhow::bail!("hotkey actions are supported on macOS and Windows only")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses() {
        let h = parse("Cmd+Shift+4").unwrap();
        assert_eq!(h.mods, vec![Modifier::Meta, Modifier::Shift]);
        assert_eq!(h.key, Named::Char('4'));
        assert_eq!(parse("ctrl+F5").unwrap().key, Named::F(5));
        assert_eq!(parse("alt+pagedown").unwrap().key, Named::PageDown);
    }
    #[test]
    fn rejects() {
        for bad in ["", "ctrl+", "ctrl", "a+b", "f13", "ctrl+foo"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
