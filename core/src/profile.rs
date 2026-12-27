use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Open an http(s)/mailto URL in the default handler.
    OpenUrl { url: String },
    /// Run a shell command on the host.
    Run { command: String },
    /// Open an application by name ("Safari") or path.
    OpenApp { app: String },
    /// Send a keyboard shortcut on the host, e.g. "ctrl+shift+k" (macOS/Windows).
    Hotkey { keys: String },
    /// Switch to another page (0-based).
    Page { page: usize },
    /// Go to the next / previous page (wraps around).
    NextPage,
    PrevPage,
    /// Shows "page / pages"; pressing it goes to the next page.
    PageIndicator,
    /// Discord voice control: sends the shortcut bound to it in Discord (Settings → Keybinds),
    /// held while the deck key is down. Record the deck key there to make it work in any app.
    Discord { control: DiscordControl, #[serde(default)] keys: String },
    /// Show another profile of the same deck, by name.
    SwitchProfile { profile: String },
    /// Make the deck's screens brighter (`delta` > 0, in percent) or dimmer.
    Brightness { delta: i8 },
    /// A whole dial at once: turning, pressing and its part of the LCD strip. Sits on the dial's press
    /// key and takes over the two turn keys beside it. `keys`: the shortcuts of `DialControl::Keys`,
    /// [turn left, press, turn right].
    Dial {
        control: DialControl,
        #[serde(default, skip_serializing_if = "no_keys")]
        keys: [String; 3],
    },
    /// Display only: the local time.
    Clock,
    /// Display only: today's date.
    Date,
    /// An action provided by an installed Stream Deck SDK plugin (`*.sdPlugin`).
    Plugin {
        uuid: String,
        #[serde(default = "empty_settings")]
        settings: serde_json::Value,
    },
    None,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiscordControl {
    Mute,
    Deafen,
    PushToTalk,
}

impl DiscordControl {
    /// Discord's own shortcut for it (push-to-talk has none, so a key nothing else uses).
    pub fn default_keys(self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            DiscordControl::Mute => "cmd+shift+m",
            #[cfg(target_os = "macos")]
            DiscordControl::Deafen => "cmd+shift+d",
            #[cfg(not(target_os = "macos"))]
            DiscordControl::Mute => "ctrl+shift+m",
            #[cfg(not(target_os = "macos"))]
            DiscordControl::Deafen => "ctrl+shift+d",
            DiscordControl::PushToTalk => "f13",
        }
    }
}

/// What a dial action controls.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DialControl {
    /// Computer volume; press mutes.
    Volume,
    /// The computer's screen; press sets full brightness.
    ScreenBrightness,
    /// The deck's own screens; press switches between dim and full.
    DeckBrightness,
    /// Previous / next track; press plays or pauses.
    Media,
    /// Previous / next page; press goes to the first one.
    Pages,
    /// Three shortcuts of the user's choice.
    Keys,
}

impl DialControl {
    /// Shown on the LCD while the key has no title of its own.
    pub fn name(self) -> &'static str {
        match self {
            DialControl::Volume => "Volume",
            DialControl::ScreenBrightness => "Screen",
            DialControl::DeckBrightness => "Deck",
            DialControl::Media => "Media",
            DialControl::Pages => "Pages",
            DialControl::Keys => "Shortcuts",
        }
    }
}

fn no_keys(k: &[String; 3]) -> bool {
    k.iter().all(String::is_empty)
}

fn empty_settings() -> serde_json::Value {
    serde_json::json!({})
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

/// Most extra keys a profile holds (Stream Deck + XL: six dials, 18 keys).
pub const MAX_STRIP: usize = 24;

/// Percent one press of a Brightness key changes the screens by.
pub const BRIGHTNESS_STEP: i8 = 10;

/// The same for one step of a deck brightness dial.
pub const DIAL_BRIGHTNESS_STEP: i8 = 5;

/// Dimmest a Brightness key goes, so the deck never turns black.
pub const MIN_BRIGHTNESS: u8 = 10;

/// Key background when none was chosen.
pub const DEFAULT_COLOR: [u8; 3] = [32, 36, 48];

fn default_color() -> [u8; 3] {
    DEFAULT_COLOR
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Page {
    pub name: String,
    pub keys: Vec<KeyCfg>,
    /// Show this page automatically while one of these apps is in front
    /// (app name or bundle id / exe name, case-insensitive, e.g. "Safari", "com.apple.Safari", "code.exe").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Profile {
    pub name: String,
    /// Layout of the virtual deck shown on iOS/iPadOS/desktop UI.
    pub cols: usize,
    pub rows: usize,
    pub brightness: u8,
    /// Extra keys after the grid: side strip (HSV293S: 3), plain buttons, and 3 per dial
    /// [turn left, press, turn right]. Indices follow the grid: cols*rows + n.
    #[serde(default)]
    pub strip: usize,
    pub pages: Vec<Page>,
    /// Switch to this profile while one of these apps is in front (see `Page::apps` for the names).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub apps: Vec<String>,
    /// Wallpaper spread over the key grid (image path); keys with the default colour show it through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// One-screen decks: nudge where key tiles are cut from the wallpaper so they line up with the
    /// boot logo between the keys, in screen px: [move right, move down, wider columns, taller rows,
    /// bigger key picture]. Older profiles saved only the first four.
    #[serde(default, skip_serializing_if = "is_zero_fit", deserialize_with = "fit_any_len")]
    pub lcd_fit: [i32; 5],
}

fn is_zero_fit(v: &[i32; 5]) -> bool {
    *v == [0; 5]
}

fn fit_any_len<'de, D: serde::Deserializer<'de>>(d: D) -> Result<[i32; 5], D::Error> {
    let v: Vec<i32> = serde::Deserialize::deserialize(d)?;
    let mut f = [0; 5];
    f.iter_mut().zip(v).for_each(|(a, b)| *a = b);
    Ok(f)
}

/// A hardware deck's profiles (`devices/<model>.json`); `active` is the one shown.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeviceFile {
    #[serde(default)]
    pub active: usize,
    pub profiles: Vec<Profile>,
}

impl DeviceFile {
    /// Also reads the older one-profile file.
    pub fn load(path: &std::path::Path) -> anyhow::Result<DeviceFile> {
        let text = std::fs::read_to_string(path)?;
        if let Ok(f) = serde_json::from_str::<DeviceFile>(&text) {
            anyhow::ensure!(!f.profiles.is_empty(), "no profiles in {}", path.display());
            return Ok(f);
        }
        Ok(DeviceFile { active: 0, profiles: vec![serde_json::from_str(&text)?] })
    }

    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        write_json(path, self)
    }
}

/// Write via a temp file and rename, so a crash never leaves half a file.
fn write_json(path: &std::path::Path, v: &impl Serialize) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_string_pretty(v)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

/// True when any of `ids` (frontmost app's names) is in `apps`, case-insensitively.
pub fn app_matches(apps: &[String], ids: &[String]) -> bool {
    apps.iter().any(|a| !a.trim().is_empty() && ids.iter().any(|id| id.eq_ignore_ascii_case(a.trim())))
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
            apps: vec![],
            background: None,
            lcd_fit: [0; 5],
            pages: vec![
                Page {
                    name: "Home".into(),
                    keys: vec![
                        k(0, "Docs", [30, 90, 200], Action::OpenUrl { url: "https://github.com".into() }),
                        k(1, "Mail", [200, 70, 50], Action::OpenUrl { url: "mailto:".into() }),
                        k(14, "More", [90, 60, 160], Action::Page { page: 1 }),
                    ],
                    apps: vec![],
                },
                Page {
                    name: "More".into(),
                    keys: vec![k(14, "Back", [90, 60, 160], Action::Page { page: 0 })],
                    apps: vec![],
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
        if self.strip > MAX_STRIP {
            return Err(format!("strip must be 0..={MAX_STRIP}"));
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
                match &k.action {
                    Action::Page { page } if *page >= self.pages.len() => {
                        return Err(format!("key {} links to missing page {}", k.index + 1, page + 1));
                    }
                    // Empty values are allowed (a key just placed and not filled in yet); they do nothing.
                    Action::Hotkey { keys } | Action::Discord { keys, .. } if !keys.trim().is_empty() => {
                        crate::hotkey::parse(keys).map_err(|e| format!("key {}: {e}", k.index + 1))?;
                    }
                    Action::Dial { control: DialControl::Keys, keys } => {
                        for s in keys.iter().filter(|s| !s.trim().is_empty()) {
                            crate::hotkey::parse(s).map_err(|e| format!("key {}: {e}", k.index + 1))?;
                        }
                    }
                    Action::OpenUrl { url } if !url.trim().is_empty() && !crate::actions::url_allowed(url) => {
                        return Err(format!("key {}: URL scheme not allowed", k.index + 1));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub fn save(&self, path: &std::path::Path) -> anyhow::Result<()> {
        write_json(path, self)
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

    /// First page bound to the app identified by any of `ids` (see `Page::apps`).
    pub fn page_for_app(&self, ids: &[String]) -> Option<usize> {
        self.pages.iter().position(|pg| app_matches(&pg.apps, ids))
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
        // Profiles saved before the key-size knob carry four numbers.
        let old = s.replacen('{', r#"{"lcd_fit":[1,2,3,4],"#, 1);
        assert_eq!(serde_json::from_str::<Profile>(&old).unwrap().lcd_fit, [1, 2, 3, 4, 0]);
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
        // A freshly placed, still empty key must not block saving.
        p.pages[0].keys[0].action = Action::OpenUrl { url: "".into() };
        p.pages[0].keys[1].action = Action::Hotkey { keys: " ".into() };
        assert!(p.validate().is_ok());
    }
    #[test]
    fn lookup() {
        let p = Profile::default();
        assert!(p.key(0, 0).is_some());
        assert!(p.key(0, 7).is_none());
    }
}
