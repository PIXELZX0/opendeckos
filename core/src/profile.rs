use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Open an http(s)/mailto URL in the default handler.
    OpenUrl { url: String },
    /// Run a shell command on the host.
    Run { command: String },
    /// Send a keyboard shortcut on the host, e.g. "ctrl+shift+k" (macOS/Windows).
    Hotkey { keys: String },
    /// Switch to another page (0-based).
    Page { page: usize },
    /// Go to the next / previous page (wraps around).
    NextPage,
    PrevPage,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KeyCfg {
    pub index: usize,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_color")]
    pub color: [u8; 3],
    /// Optional image path (PNG/JPEG) drawn on hardware keys.
    #[serde(default)]
    pub icon: Option<String>,
    pub action: Action,
}

/// A rotary dial (Stream Deck +). Its label is shown on the touch strip above it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DialCfg {
    pub index: usize,
    #[serde(default)]
    pub label: String,
    #[serde(default = "default_color")]
    pub color: [u8; 3],
    #[serde(default)]
    pub icon: Option<String>,
    /// Dial push, or a tap on its touch strip segment.
    #[serde(default = "no_action")]
    pub press: Action,
    /// One detent counter-clockwise / clockwise.
    #[serde(default = "no_action")]
    pub left: Action,
    #[serde(default = "no_action")]
    pub right: Action,
}

fn no_action() -> Action {
    Action::None
}

fn default_color() -> [u8; 3] {
    [32, 36, 48]
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Page {
    pub name: String,
    pub keys: Vec<KeyCfg>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dials: Vec<DialCfg>,
}

impl Page {
    /// Every action on this page, for fixing up page links.
    pub(crate) fn actions_mut(&mut self) -> impl Iterator<Item = &mut Action> {
        let dials = self.dials.iter_mut().flat_map(|d| [&mut d.press, &mut d.left, &mut d.right]);
        self.keys.iter_mut().map(|k| &mut k.action).chain(dials)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub name: String,
    /// Layout of the virtual deck shown on iOS/iPadOS/desktop UI.
    pub cols: usize,
    pub rows: usize,
    pub brightness: u8,
    /// Extra keys in the side strip (Mirabox HSV293S: 3). Indices follow the grid: cols*rows + n.
    #[serde(default)]
    pub strip: usize,
    /// The strip keys are touch points (Neo) rather than little LCD segments.
    #[serde(default)]
    pub strip_touch: bool,
    /// Rotary dials shown by editors and remotes (0 = none).
    #[serde(default)]
    pub dials: usize,
    /// A touch LCD strip sits above the dials (+, + XL).
    #[serde(default)]
    pub lcd: bool,
    pub pages: Vec<Page>,
}

impl Default for Profile {
    fn default() -> Self {
        let k = |i, l: &str, c: [u8; 3], a| KeyCfg { index: i, label: l.into(), color: c, icon: None, action: a };
        Profile {
            name: "Default".into(),
            cols: 5,
            rows: 3,
            brightness: 70,
            strip: 0,
            strip_touch: false,
            dials: 0,
            lcd: false,
            pages: vec![
                Page {
                    name: "Home".into(),
                    keys: vec![
                        k(0, "Docs", [30, 90, 200], Action::OpenUrl { url: "https://github.com".into() }),
                        k(1, "Mail", [200, 70, 50], Action::OpenUrl { url: "mailto:".into() }),
                        k(14, "More", [90, 60, 160], Action::Page { page: 1 }),
                    ],
                    dials: vec![],
                },
                Page {
                    name: "More".into(),
                    keys: vec![k(14, "Back", [90, 60, 160], Action::Page { page: 0 })],
                    dials: vec![],
                },
            ],
        }
    }
}

impl Profile {
    /// Reject profiles that would break the host or UI.
    pub fn validate(&self) -> Result<(), String> {
        if !(1..=16).contains(&self.cols) || !(1..=8).contains(&self.rows) || self.cols * self.rows + self.strip > 64 {
            return Err("cols must be 1..=16, rows 1..=8, at most 64 keys".into());
        }
        if self.dials > 8 {
            return Err("dials must be 0..=8".into());
        }
        if self.strip > 8 {
            return Err("strip must be 0..=8".into());
        }
        if self.brightness > 100 {
            return Err("brightness must be 0..=100".into());
        }
        if self.pages.is_empty() || self.pages.len() > 64 {
            return Err("1..=64 pages required".into());
        }
        for pg in &self.pages {
            for k in &pg.keys {
                if k.index >= 64 {
                    return Err(format!("key index {} out of range", k.index));
                }
                if pg.keys.iter().filter(|o| o.index == k.index).count() > 1 {
                    return Err(format!("duplicate key index {} on page '{}'", k.index, pg.name));
                }
                self.check_action(&k.action).map_err(|e| format!("key {}{e}", k.index))?;
            }
            for d in &pg.dials {
                if d.index >= 8 {
                    return Err(format!("dial index {} out of range", d.index));
                }
                if pg.dials.iter().filter(|o| o.index == d.index).count() > 1 {
                    return Err(format!("duplicate dial index {} on page '{}'", d.index, pg.name));
                }
                for a in [&d.press, &d.left, &d.right] {
                    self.check_action(a).map_err(|e| format!("dial {}{e}", d.index))?;
                }
            }
        }
        Ok(())
    }

    /// Error text is a suffix for "key N" / "dial N".
    fn check_action(&self, a: &Action) -> Result<(), String> {
        match a {
            Action::Page { page } if *page >= self.pages.len() => Err(format!(" links to missing page {page}")),
            Action::Hotkey { keys } => crate::hotkey::parse(keys).map(|_| ()).map_err(|e| format!(": {e}")),
            Action::OpenUrl { url } if !crate::actions::url_allowed(url) => Err(": URL scheme not allowed".into()),
            _ => Ok(()),
        }
    }

    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn load(path: &std::path::Path) -> anyhow::Result<Profile> {
        Ok(serde_json::from_str(&std::fs::read_to_string(path)?)?)
    }

    pub fn load_or_create(path: &std::path::Path) -> anyhow::Result<Profile> {
        if path.exists() {
            return Self::load(path);
        }
        let p = Profile::default();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, serde_json::to_string_pretty(&p)?)?;
        Ok(p)
    }

    pub fn dial(&self, page: usize, index: usize) -> Option<&DialCfg> {
        self.pages.get(page)?.dials.iter().find(|d| d.index == index)
    }

    pub fn key(&self, page: usize, index: usize) -> Option<&KeyCfg> {
        self.pages.get(page)?.keys.iter().find(|k| k.index == index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        let p = Profile::default();
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Profile>(&s).unwrap(), p);
    }
    #[test]
    fn validation() {
        assert!(Profile::default().validate().is_ok());
        let mut p = Profile::default();
        p.pages[0].keys[2].action = Action::Page { page: 9 };
        assert!(p.validate().is_err());
        let mut p = Profile::default();
        p.pages[0].keys[0].action = Action::Hotkey { keys: "ctrl+".into() };
        assert!(p.validate().is_err());
        let mut p = Profile::default();
        p.pages[0].keys[0].action = Action::OpenUrl { url: "file:///x".into() };
        assert!(p.validate().is_err());
    }
    #[test]
    fn lookup() {
        let p = Profile::default();
        assert!(p.key(0, 0).is_some());
        assert!(p.key(0, 7).is_none());
    }
}
