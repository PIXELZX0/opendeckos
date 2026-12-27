use crate::actions::{self, Outcome};
use crate::plugins::{Catalog, Cmd};
use crate::levels::{Level, Levels};
use crate::media::Media;
use crate::profile::{DIAL_BRIGHTNESS_STEP, MAX_STRIP, MIN_BRIGHTNESS, app_matches, Action, DeviceFile, DialControl, KeyCfg, Page, Profile};
use crate::{icons, render};
use image::{DynamicImage, RgbImage};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use tokio::sync::{broadcast, mpsc::UnboundedSender};

/// What a plugin changed on one of its keys at runtime (not saved in the profile).
#[derive(Default, Clone)]
pub struct Overlay {
    pub title: Option<String>,
    pub image: Option<Arc<DynamicImage>>,
    pub state: usize,
    /// Some(true) = showOk, Some(false) = showAlert, shown briefly.
    pub flash: Option<bool>,
}

/// Stream Deck SDK "context": identifies one key position on one page of one deck.
/// `dev` "" is the default profile (remote deck); hardware decks are named by model.
pub fn context(dev: &str, page: usize, index: usize) -> String {
    if dev.is_empty() { format!("p{page}k{index}") } else { format!("{dev}|p{page}k{index}") }
}

pub fn parse_context(ctx: &str) -> Option<(String, usize, usize)> {
    let (dev, pk) = ctx.rsplit_once('|').unwrap_or(("", ctx));
    let (p, k) = pk.strip_prefix('p')?.split_once('k')?;
    Some((dev.to_string(), p.parse().ok()?, k.parse().ok()?))
}

#[derive(Serialize, Clone)]
pub struct KeyView {
    pub index: usize,
    pub label: String,
    pub color: [u8; 3],
}

#[derive(Serialize, Clone)]
pub struct State {
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub cols: usize,
    pub rows: usize,
    pub strip: usize,
    pub page: usize,
    pub page_name: String,
    pub keys: Vec<KeyView>,
    pub devices: Vec<String>,
}

/// One deck: its profiles (each with pages) and what it shows right now.
struct Deck {
    profiles: Vec<Profile>,
    active: usize,
    /// Shape of the connected hardware (None for the remote deck / never connected this run).
    layout: Option<Layout>,
    page: usize,
    /// Set while an app-bound page is shown automatically: the page to go back to afterwards.
    app_return: Option<usize>,
    /// Set while an app-bound profile is shown automatically: the profile to go back to.
    profile_return: Option<usize>,
}

impl Deck {
    fn new(profiles: Vec<Profile>, active: usize) -> Self {
        let active = active.min(profiles.len().saturating_sub(1));
        Deck { profiles, active, layout: None, page: 0, app_return: None, profile_return: None }
    }
    fn profile(&self) -> &Profile {
        &self.profiles[self.active]
    }
    /// Turn single-line profiles saved the other way round (AU05 used to be 3x1, now 1x3) to the
    /// hardware's shape. Key indices stay the same, so nothing moves. True if anything changed.
    fn fit(&mut self, l: Layout) -> bool {
        let mut changed = false;
        for p in &mut self.profiles {
            if (p.cols, p.rows) == (l.rows, l.cols) && l.cols.min(l.rows) == 1 && l.cols != l.rows {
                (p.cols, p.rows) = (l.cols, l.rows);
                changed = true;
            }
        }
        changed
    }
    /// Show profile `i` from its first page.
    fn show(&mut self, i: usize) {
        if i != self.active {
            self.active = i;
            self.page = 0;
            self.app_return = None;
        }
    }
}

/// Layout a deck needs from its profile (set from the hardware on first connect).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub cols: usize,
    pub rows: usize,
    pub strip: usize,
    /// Dials at the end of the strip, 3 keys each [left, press, right].
    pub dials: usize,
    /// One screen behind the keys (HSV293S): the wallpaper is cut where the keys really sit.
    pub lcd: Option<crate::device::Lcd>,
}

impl Layout {
    /// The dial key `key` belongs to: (its press key, 0 turn left / 1 press / 2 turn right).
    pub fn dial_part(&self, key: usize) -> Option<(usize, usize)> {
        let first = self.cols * self.rows + self.strip.checked_sub(self.dials * 3)?;
        let n = key.checked_sub(first).filter(|n| *n < self.dials * 3)?;
        Some((key - n % 3 + 1, n % 3))
    }
}

/// The plain action one part (see `Layout::dial_part`) of a dial action stands for.
fn dial_action(control: DialControl, keys: &[String; 3], part: usize, brightness: u8) -> Action {
    let hotkey = |k: [&str; 3]| Action::Hotkey { keys: k[part].into() };
    match control {
        DialControl::Volume => hotkey(["volumedown", "mute", "volumeup"]),
        DialControl::ScreenBrightness => hotkey(["brightnessdown", "brightnessup", "brightnessup"]),
        DialControl::DeckBrightness => {
            let full = if brightness > 50 { -100 } else { 100 };
            Action::Brightness { delta: [-DIAL_BRIGHTNESS_STEP, full, DIAL_BRIGHTNESS_STEP][part] }
        }
        DialControl::Media => hotkey(["prevtrack", "playpause", "nexttrack"]),
        DialControl::Pages => [Action::PrevPage, Action::Page { page: 0 }, Action::NextPage][part].clone(),
        DialControl::Keys => Action::Hotkey { keys: keys[part].clone() },
    }
}

/// Writing a wallpaper into a deck's boot logo (experimental, see `Deck::set_logo`).
#[derive(Debug, Clone, PartialEq)]
pub enum LogoWrite {
    Pending,
    Writing,
    Done(Result<(), String>),
}

/// A held deck key that needs a release.
enum Held {
    /// Plugin key: its context at press time.
    Plugin(String),
    /// Shortcut held down while the key is.
    Hotkey(crate::hotkey::HotKey),
}

pub struct Host {
    pub token: String,
    /// Default profile file; device profiles live in `devices/` next to it.
    path: Option<std::path::PathBuf>,
    decks: Mutex<BTreeMap<String, Deck>>,
    devices: Mutex<Vec<String>>,
    /// Bumped whenever the visible state changes; the hardware loop redraws on change.
    pub version: Arc<AtomicU64>,
    pub changed: broadcast::Sender<()>,
    /// Remote decks (phones, browsers) connected right now.
    pub remotes: AtomicUsize,
    overlays: Mutex<HashMap<String, Overlay>>,
    catalog: Mutex<Arc<Catalog>>,
    icons: Mutex<HashMap<PathBuf, Option<Arc<DynamicImage>>>>,
    /// Default pictures (favicons, app icons) by source; None while loading or when unavailable.
    auto_icons: Arc<Mutex<HashMap<String, Option<Arc<DynamicImage>>>>>,
    plugin_tx: OnceLock<UnboundedSender<Cmd>>,
    /// Keys currently held: (deck, key index) -> what to let go of on release.
    held: Mutex<HashMap<(String, usize), Held>>,
    /// Port of the Stream Deck SDK WebSocket (plugins and property inspectors), once started.
    pub plugin_port: OnceLock<u16>,
    logo: Mutex<HashMap<String, LogoWrite>>,
    battery: Mutex<HashMap<String, crate::device::Battery>>,
    levels: Mutex<Levels>,
    media: Mutex<Option<Media>>,
    /// Levels a key changed and `levels::watch` has not read yet: [volume, screen].
    stale: (Mutex<[bool; 2]>, Condvar),
}

impl Host {
    pub fn new(profile: Profile, token: String) -> Self {
        Host {
            token,
            path: None,
            decks: Mutex::new(BTreeMap::from([(String::new(), Deck::new(vec![profile], 0))])),
            devices: Mutex::new(vec![]),
            version: Arc::new(AtomicU64::new(1)),
            auto_icons: Arc::new(Mutex::new(HashMap::new())),
            changed: broadcast::channel(64).0,
            remotes: AtomicUsize::new(0),
            overlays: Mutex::new(HashMap::new()),
            catalog: Mutex::new(Arc::new(Catalog::default())),
            icons: Mutex::new(HashMap::new()),
            plugin_tx: OnceLock::new(),
            held: Mutex::new(HashMap::new()),
            plugin_port: OnceLock::new(),
            logo: Mutex::new(HashMap::new()),
            battery: Mutex::new(HashMap::new()),
            levels: Mutex::new(Levels::default()),
            media: Mutex::new(None),
            stale: Default::default(),
        }
    }

    /// Where `set_profile` persists the default profile (device profiles go to `devices/` beside it).
    pub fn with_path(mut self, path: std::path::PathBuf) -> Self {
        self.path = Some(path);
        self
    }

    fn path_for(&self, dev: &str) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        if dev.is_empty() {
            return Some(path.clone());
        }
        let slug: String = dev.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        Some(path.with_file_name("devices").join(format!("{slug}.json")))
    }

    /// Persist `dev`'s profiles. The remote deck ("") has one profile in `profile.json`.
    /// The active profile saved is the one the user picked, not one an app switched to.
    fn persist(&self, dev: &str, d: &Deck) -> Result<(), String> {
        let Some(path) = self.path_for(dev) else { return Ok(()) };
        let r = if dev.is_empty() {
            d.profiles[0].save(&path)
        } else {
            DeviceFile { active: d.profile_return.unwrap_or(d.active), profiles: d.profiles.clone() }.save(&path)
        };
        r.map_err(|e| format!("save failed: {e}"))
    }

    /// Make sure `dev` has profiles: load its file, or start one shaped like the hardware.
    pub fn add_device(&self, dev: &str, layout: Layout) {
        {
            let mut decks = self.decks.lock().unwrap();
            if let Some(d) = decks.get_mut(dev) {
                d.layout = Some(layout);
                if d.fit(layout) {
                    if let Err(e) = self.persist(dev, d) {
                        eprintln!("saving profile for {dev}: {e}");
                    }
                    drop(decks);
                    self.notify();
                }
                return;
            }
        }
        let path = self.path_for(dev);
        let file = path.as_deref().filter(|p| p.exists()).and_then(|p| DeviceFile::load(p).ok());
        let mut deck = match file {
            Some(f) => Deck::new(f.profiles, f.active),
            None => {
                // Same grid as the default profile: start from it, so setups made before
                // per-device profiles keep working. Otherwise an empty profile shaped like the deck.
                let def = self.profile("");
                let p = if def.cols == layout.cols && def.rows == layout.rows {
                    Profile { name: "Default".into(), strip: layout.strip.min(MAX_STRIP), apps: vec![], ..def }
                } else {
                    Profile {
                        name: "Default".into(),
                        cols: layout.cols.clamp(1, 16),
                        rows: layout.rows.clamp(1, 8),
                        strip: layout.strip.min(MAX_STRIP),
                        brightness: def.brightness,
                        pages: vec![Page { name: "Home".into(), ..Default::default() }],
                        apps: vec![],
                        background: None,
                        lcd_fit: [0; 5],
                    }
                };
                let d = Deck::new(vec![p], 0);
                if let Err(e) = self.persist(dev, &d) {
                    eprintln!("saving profile for {dev}: {e}");
                }
                d
            }
        };
        deck.layout = Some(layout);
        if deck.fit(layout) {
            if let Err(e) = self.persist(dev, &deck) {
                eprintln!("saving profile for {dev}: {e}");
            }
        }
        self.decks.lock().unwrap().entry(dev.to_string()).or_insert(deck);
        self.notify();
    }

    /// Every deck with a profile: "" (default / remote) first, then hardware decks by name.
    pub fn decks(&self) -> Vec<String> {
        self.decks.lock().unwrap().keys().cloned().collect()
    }

    /// Validate, persist and apply `dev`'s active profile.
    pub fn set_profile(&self, dev: &str, p: Profile) -> Result<(), String> {
        let i = self.profiles(dev).1;
        self.set_profile_at(dev, i, p)
    }

    /// Validate, persist and apply profile `i` of `dev`.
    pub fn set_profile_at(&self, dev: &str, i: usize, p: Profile) -> Result<(), String> {
        p.validate()?;
        let mut decks = self.decks.lock().unwrap();
        let d = decks.entry(dev.to_string()).or_insert_with(|| Deck::new(vec![p.clone()], 0));
        let Some(slot) = d.profiles.get_mut(i) else { return Err(format!("no profile {i}")) };
        let old = std::mem::replace(slot, p);
        if let Err(e) = self.persist(dev, d) {
            d.profiles[i] = old;
            return Err(e);
        }
        let pages = d.profile().pages.len();
        if d.page >= pages {
            d.page = 0;
        }
        if d.app_return.is_some_and(|r| r >= pages) {
            d.app_return = Some(0);
        }
        drop(decks);
        self.notify();
        Ok(())
    }

    /// `dev`'s active profile; an unknown deck gets the default one.
    pub fn profile(&self, dev: &str) -> Profile {
        let decks = self.decks.lock().unwrap();
        decks.get(dev).or_else(|| decks.get("")).map(|d| d.profile().clone()).unwrap_or_default()
    }

    /// Profile `i` of `dev`.
    pub fn profile_at(&self, dev: &str, i: usize) -> Option<Profile> {
        self.decks.lock().unwrap().get(dev)?.profiles.get(i).cloned()
    }

    /// Names of `dev`'s profiles and the index of the active one.
    pub fn profiles(&self, dev: &str) -> (Vec<String>, usize) {
        self.decks.lock().unwrap().get(dev).map_or((vec![], 0), |d| (d.profiles.iter().map(|p| p.name.clone()).collect(), d.active))
    }

    /// Show profile `i` on `dev` (and remember it as the deck's profile).
    pub fn select_profile(&self, dev: &str, i: usize) {
        let mut decks = self.decks.lock().unwrap();
        let Some(d) = decks.get_mut(dev) else { return };
        if i >= d.profiles.len() {
            return;
        }
        d.show(i);
        d.profile_return = None;
        if let Err(e) = self.persist(dev, d) {
            eprintln!("{e}");
        }
        drop(decks);
        self.notify();
    }

    /// Add an empty profile shaped like the active one and show it. Not for the remote deck.
    pub fn add_profile(&self, dev: &str, name: &str) -> Option<usize> {
        if dev.is_empty() {
            return None;
        }
        let mut decks = self.decks.lock().unwrap();
        let d = decks.get_mut(dev)?;
        let cur = d.profile();
        let p = Profile { name: name.into(), pages: vec![Page { name: "Home".into(), ..Default::default() }], apps: vec![], ..cur.clone() };
        d.profiles.push(p);
        let i = d.profiles.len() - 1;
        d.show(i);
        d.profile_return = None;
        let r = self.persist(dev, d);
        drop(decks);
        if let Err(e) = r {
            eprintln!("{e}");
        }
        self.notify();
        Some(i)
    }

    /// Delete profile `i` (never the last one).
    pub fn remove_profile(&self, dev: &str, i: usize) -> bool {
        let mut decks = self.decks.lock().unwrap();
        let Some(d) = decks.get_mut(dev) else { return false };
        if d.profiles.len() <= 1 || i >= d.profiles.len() {
            return false;
        }
        d.profiles.remove(i);
        if d.active >= i && d.active > 0 {
            d.active -= 1;
        }
        d.page = 0;
        d.app_return = None;
        d.profile_return = None;
        let r = self.persist(dev, d);
        drop(decks);
        if let Err(e) = r {
            eprintln!("{e}");
        }
        self.notify();
        true
    }

    /// Hardware shape of `dev`, once it has connected.
    pub fn layout(&self, dev: &str) -> Option<Layout> {
        self.decks.lock().unwrap().get(dev).and_then(|d| d.layout)
    }

    /// Ask the hardware loop to write `dev`'s wallpaper into the deck's boot logo.
    pub fn request_logo(&self, dev: &str) {
        self.logo.lock().unwrap().insert(dev.to_string(), LogoWrite::Pending);
        self.notify();
    }

    /// Battery of a connected wireless deck.
    pub fn battery(&self, dev: &str) -> Option<crate::device::Battery> {
        self.battery.lock().unwrap().get(dev).copied()
    }

    /// Only redraws when the battery changed (it is polled every pass).
    pub fn set_battery(&self, dev: &str, b: Option<crate::device::Battery>) {
        let mut m = self.battery.lock().unwrap();
        let changed = match b {
            Some(b) => m.insert(dev.to_string(), b) != Some(b),
            None => m.remove(dev).is_some(),
        };
        drop(m);
        if changed {
            self.notify();
        }
    }

    /// Wait until a key changes a level, at most `max`; tells which did: [volume, screen].
    pub fn wait_levels(&self, max: std::time::Duration) -> [bool; 2] {
        let (m, c) = &self.stale;
        let mut g = c.wait_timeout_while(m.lock().unwrap(), max, |s| *s == [false; 2]).unwrap().0;
        std::mem::take(&mut *g)
    }

    fn level_changed(&self, l: Level) {
        self.stale.0.lock().unwrap()[(l == Level::Screen) as usize] = true;
        self.stale.1.notify_all();
    }

    /// Only redraws when a level changed.
    pub fn update_levels(&self, f: impl FnOnce(&mut Levels)) {
        let mut l = self.levels.lock().unwrap();
        let old = *l;
        f(&mut l);
        let changed = *l != old;
        drop(l);
        if changed {
            self.notify();
        }
    }

    /// What the computer plays now; only redraws when it changed.
    pub fn set_media(&self, m: Option<Media>) {
        let changed = std::mem::replace(&mut *self.media.lock().unwrap(), m.clone()) != m;
        if changed {
            self.notify();
        }
    }

    /// Whether a connected deck shows a dial action for `control` right now.
    pub fn shows_dial(&self, control: DialControl) -> bool {
        self.devices().iter().any(|d| {
            let (p, page) = (self.profile(d), self.page(d));
            p.pages.get(page).is_some_and(|pg| pg.keys.iter().any(|k| matches!(k.action, Action::Dial { control: c, .. } if c == control)))
        })
    }

    pub fn logo_state(&self, dev: &str) -> Option<LogoWrite> {
        self.logo.lock().unwrap().get(dev).cloned()
    }

    pub fn set_logo_state(&self, dev: &str, st: LogoWrite) {
        self.logo.lock().unwrap().insert(dev.to_string(), st);
    }

    /// The whole wallpaper as the deck shows it: the screen size for one-screen decks,
    /// else the key grid as if keys touched (`size` px each). None without a wallpaper.
    pub fn wallpaper_canvas(&self, dev: &str, size: u32) -> Option<Arc<DynamicImage>> {
        let p = self.profile(dev);
        let path = p.background.as_deref().filter(|s| !s.trim().is_empty())?;
        let (w, h) = match self.layout(dev).and_then(|l| l.lcd) {
            Some(l) => (l.w, l.h),
            None => (p.cols as u32 * size, p.rows as u32 * size),
        };
        let key = format!("wallpaper|{path}|{w}x{h}");
        if let Some(hit) = self.auto_icons.lock().unwrap().get(&key).cloned() {
            return hit;
        }
        let img = self.icon(Path::new(path)).map(|i| Arc::new(DynamicImage::ImageRgb8(i.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgb8())));
        self.auto_icons.lock().unwrap().insert(key, img.clone());
        img
    }

    /// Redraw everything (e.g. the minute changed and clocks must update).
    pub fn bump(&self) {
        self.notify();
    }

    pub fn page(&self, dev: &str) -> usize {
        self.decks.lock().unwrap().get(dev).map_or(0, |d| d.page)
    }

    pub fn set_devices(&self, names: Vec<String>) {
        let mut d = self.devices.lock().unwrap();
        if *d != names {
            *d = names;
            drop(d);
            self.notify();
        }
    }

    /// Connected hardware decks.
    pub fn devices(&self) -> Vec<String> {
        self.devices.lock().unwrap().clone()
    }

    fn notify(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
        let _ = self.changed.send(());
    }

    pub fn state(&self, dev: &str) -> State {
        let p = self.profile(dev);
        let page = self.page(dev).min(p.pages.len().saturating_sub(1));
        let pg = p.pages.get(page);
        State {
            kind: "state",
            cols: p.cols,
            rows: p.rows,
            strip: p.strip,
            page,
            page_name: pg.map(|x| x.name.clone()).unwrap_or_default(),
            keys: pg
                .map(|x| {
                    x.keys
                        .iter()
                        .map(|k| {
                            let mut label = k.label.clone();
                            if label.is_empty() && matches!(k.action, Action::Plugin { .. }) {
                                label = self.overlay(&context(dev, page, k.index)).title.unwrap_or_default();
                            }
                            KeyView { index: k.index, label, color: k.color }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            devices: self.devices(),
        }
    }

    /// Handle a key press on deck `dev` (hardware or a remote client).
    pub fn press(&self, dev: &str, key: usize) {
        // A release the deck never reported: let go of the old press first so nothing sticks.
        if self.held.lock().unwrap().contains_key(&(dev.to_string(), key)) {
            self.release(dev, key);
        }
        let page = self.page(dev);
        let Some((action, dial)) = self.action_at(dev, page, key) else { return };
        if let Action::Plugin { .. } = action {
            let ctx = context(dev, page, key);
            self.held.lock().unwrap().insert((dev.to_string(), key), Held::Plugin(ctx.clone()));
            self.send_plugin(Cmd::KeyDown(ctx));
            return;
        }
        if let Action::SwitchProfile { profile } = &action {
            match self.profiles(dev).0.iter().position(|n| n.eq_ignore_ascii_case(profile.trim())) {
                Some(i) => self.select_profile(dev, i),
                None => eprintln!("no profile named {profile:?} on {dev:?}"),
            }
            return;
        }
        if let Action::Brightness { delta } = action {
            // The remote deck has no backlight of its own: its keys dim the connected decks.
            let decks = if dev.is_empty() { self.devices() } else { vec![dev.to_string()] };
            for d in decks {
                self.step_brightness(&d, delta);
            }
            return;
        }
        // Shortcuts stay down while the key is held (push-to-talk, hold-to-scroll...).
        if let Action::Hotkey { keys } | Action::Discord { keys, .. } = &action {
            if keys.trim().is_empty() {
                return;
            }
            let res = crate::hotkey::parse(keys).map_err(anyhow::Error::msg).and_then(|hk| {
                // Pushing the screen dial means full brightness: enough steps to get there from anywhere.
                let presses = if dial == Some((DialControl::ScreenBrightness, 1)) { 16 } else { 1 };
                for _ in 0..presses {
                    crate::hotkey::send_phase(&hk, crate::hotkey::Phase::Down)?;
                }
                use crate::hotkey::Named::*;
                match hk.key {
                    VolumeUp | VolumeDown | Mute => self.level_changed(Level::Volume),
                    BrightnessUp | BrightnessDown => self.level_changed(Level::Screen),
                    _ => {}
                }
                self.held.lock().unwrap().insert((dev.to_string(), key), Held::Hotkey(hk));
                Ok(())
            });
            if let Err(e) = res {
                eprintln!("action failed: {e:#}");
            }
            return;
        }
        let pages = self.profile(dev).pages.len().max(1);
        match actions::run(&action) {
            Ok(Outcome::SwitchPage(n)) => self.set_page(dev, n),
            Ok(Outcome::NextPage) => self.set_page(dev, (page + 1) % pages),
            Ok(Outcome::PrevPage) => self.set_page(dev, (page + pages - 1) % pages),
            Ok(Outcome::Done) => {}
            Err(e) => eprintln!("action failed: {e:#}"),
        }
    }

    /// What pressing `key` does. A dial action answers for all three keys of its dial; the second
    /// value then tells its control and the part used. On an ordinary key it acts as a push.
    fn action_at(&self, dev: &str, page: usize, key: usize) -> Option<(Action, Option<(DialControl, usize)>)> {
        let p = self.profile(dev);
        let (press, part) = self.layout(dev).and_then(|l| l.dial_part(key)).unwrap_or((key, 1));
        if let Some(Action::Dial { control, keys }) = p.key(page, press).map(|k| &k.action) {
            return Some((dial_action(*control, keys, part, p.brightness), Some((*control, part))));
        }
        Some((p.key(page, key)?.action.clone(), None))
    }

    /// Key released: plugins get `keyUp`, held shortcuts are let go; other built-in actions fire on press.
    /// Uses what the press held, so the right thing is released even if the page changed meanwhile.
    pub fn release(&self, dev: &str, key: usize) {
        let held = self.held.lock().unwrap().remove(&(dev.to_string(), key));
        match held {
            Some(Held::Plugin(ctx)) => {
                self.send_plugin(Cmd::KeyUp(ctx));
            }
            Some(Held::Hotkey(hk)) => {
                if let Err(e) = crate::hotkey::send_phase(&hk, crate::hotkey::Phase::Up) {
                    eprintln!("releasing shortcut failed: {e:#}");
                }
            }
            None => {}
        }
    }

    /// Release every key held on `dev` (it was unplugged), so no shortcut stays stuck down.
    pub fn release_all(&self, dev: &str) {
        let keys: Vec<usize> = self.held.lock().unwrap().keys().filter(|(d, _)| d == dev).map(|(_, k)| *k).collect();
        for k in keys {
            self.release(dev, k);
        }
    }

    /// Change the brightness of `dev`'s active profile by `delta` percent and save it.
    pub fn step_brightness(&self, dev: &str, delta: i8) {
        let mut decks = self.decks.lock().unwrap();
        let Some(d) = decks.get_mut(dev) else { return };
        let a = d.active;
        let b = &mut d.profiles[a].brightness;
        let new = (*b as i16 + delta as i16).clamp(MIN_BRIGHTNESS as i16, 100) as u8;
        if *b == new {
            return;
        }
        *b = new;
        if let Err(e) = self.persist(dev, d) {
            eprintln!("{e}");
        }
        drop(decks);
        self.notify();
    }

    /// Show the next (`delta` 1) or previous (-1) page, wrapping around.
    pub fn step_page(&self, dev: &str, delta: isize) {
        let pages = self.profile(dev).pages.len().max(1) as isize;
        self.set_page(dev, (self.page(dev) as isize + delta).rem_euclid(pages) as usize);
    }

    /// Show page `n` on deck `dev`. Ignored if the page does not exist.
    pub fn set_page(&self, dev: &str, n: usize) {
        let mut decks = self.decks.lock().unwrap();
        let Some(d) = decks.get_mut(dev) else { return };
        if n < d.profile().pages.len() && d.page != n {
            d.page = n;
            drop(decks);
            self.notify();
        }
    }

    /// App bindings of every deck (profiles and pages), to notice edits (see `focus::watch`).
    pub fn app_bindings(&self) -> Vec<Vec<String>> {
        let decks = self.decks.lock().unwrap();
        decks.values().flat_map(|d| d.profiles.iter().flat_map(|p| std::iter::once(p.apps.clone()).chain(p.pages.iter().map(|pg| pg.apps.clone())))).collect()
    }

    /// The frontmost app changed. On every deck: show the profile bound to it (`Profile::apps`)
    /// or go back to the one shown before; then likewise for pages of that profile (`Page::apps`).
    pub fn app_focus(&self, ids: &[String]) {
        let mut changed = false;
        for d in self.decks.lock().unwrap().values_mut() {
            let before = (d.active, d.page);
            match d.profiles.iter().position(|p| app_matches(&p.apps, ids)) {
                Some(t) => {
                    if t != d.active {
                        d.profile_return.get_or_insert(d.active);
                        d.show(t);
                    }
                }
                None => {
                    if let Some(r) = d.profile_return.take() {
                        d.show(r.min(d.profiles.len() - 1));
                    }
                }
            }
            match d.profile().page_for_app(ids) {
                Some(t) => {
                    d.app_return.get_or_insert(d.page);
                    d.page = t;
                }
                None => {
                    if let Some(r) = d.app_return.take() {
                        d.page = r.min(d.profile().pages.len().saturating_sub(1));
                    }
                }
            }
            changed |= (d.active, d.page) != before;
        }
        if changed {
            self.notify();
        }
    }

    // ---- plugins ------------------------------------------------------------------------------

    pub fn catalog(&self) -> Arc<Catalog> {
        self.catalog.lock().unwrap().clone()
    }

    pub fn set_catalog(&self, c: Catalog) {
        *self.catalog.lock().unwrap() = Arc::new(c);
        self.icons.lock().unwrap().clear();
        self.notify();
    }

    pub fn connect_plugins(&self, tx: UnboundedSender<Cmd>) {
        let _ = self.plugin_tx.set(tx);
    }

    /// Returns false when no plugin runtime is running.
    pub fn send_plugin(&self, cmd: Cmd) -> bool {
        self.plugin_tx.get().is_some_and(|tx| tx.send(cmd).is_ok())
    }

    pub fn overlay(&self, ctx: &str) -> Overlay {
        self.overlays.lock().unwrap().get(ctx).cloned().unwrap_or_default()
    }

    pub fn update_overlay(&self, ctx: &str, f: impl FnOnce(&mut Overlay)) {
        f(self.overlays.lock().unwrap().entry(ctx.to_string()).or_default());
        self.notify();
    }

    pub fn clear_overlay(&self, ctx: &str) {
        if self.overlays.lock().unwrap().remove(ctx).is_some() {
            self.notify();
        }
    }

    /// Store a plugin key's settings (from `setSettings`) and persist the profile.
    pub fn set_key_settings(&self, ctx: &str, settings: serde_json::Value) -> bool {
        let Some((dev, page, index)) = parse_context(ctx) else { return false };
        let mut decks = self.decks.lock().unwrap();
        let Some(d) = decks.get_mut(&dev) else { return false };
        let a = d.active;
        let p = &mut d.profiles[a];
        let Some(k) = p.pages.get_mut(page).and_then(|pg| pg.keys.iter_mut().find(|k| k.index == index)) else { return false };
        let Action::Plugin { settings: s, .. } = &mut k.action else { return false };
        if *s == settings {
            return true;
        }
        *s = settings;
        if let Err(e) = self.persist(&dev, d) {
            eprintln!("saving plugin settings failed: {e}");
        }
        drop(decks);
        self.notify();
        true
    }

    fn icon(&self, path: &Path) -> Option<Arc<DynamicImage>> {
        if let Some(hit) = self.icons.lock().unwrap().get(path) {
            return hit.clone();
        }
        let img = render::load_image(path).map(Arc::new);
        self.icons.lock().unwrap().insert(path.to_path_buf(), img.clone());
        img
    }

    /// Render `cfg` as it would appear at `ctx`, including plugin titles/images/state.
    pub fn render_cfg(&self, cfg: Option<&KeyCfg>, ctx: &str, size: u32) -> RgbImage {
        let bg = self.wallpaper_tile(ctx, size);
        let Some(cfg) = cfg else { return bg.unwrap_or_else(|| render::render_key(None, size)) };
        let custom = cfg.icon.as_deref().and_then(|p| self.icon(Path::new(p)));
        let plain = cfg.color == crate::profile::DEFAULT_COLOR || cfg.color == [0, 0, 0];
        // Keys without a colour of their own let the wallpaper show through.
        let bg = bg.filter(|_| plain);
        // The action's colour tile unless the user picked a background colour or there is a wallpaper.
        let tiled = plain && bg.is_none();
        let compose = |color: [u8; 3], image: Option<&DynamicImage>, title: &str, flash: Option<bool>| match &bg {
            Some(b) => render::compose_over(b.clone(), image, title, flash),
            None => render::compose(color, image, title, flash, size),
        };
        // Text keys (clock, date, page indicator) use the tile's colour as a flat background.
        let text_color = match icons::tile(&cfg.action) {
            Some((_, bottom)) if tiled => [(bottom >> 16) as u8, (bottom >> 8) as u8, bottom as u8],
            _ => cfg.color,
        };
        if let Action::PageIndicator = cfg.action {
            let (dev, page, _) = parse_context(ctx).unwrap_or_default();
            let p = self.profile(&dev);
            let name = p.pages.get(page).map_or("", |pg| pg.name.as_str());
            let title = if cfg.label.is_empty() { format!("{} / {}\n{name}", page + 1, p.pages.len()) } else { cfg.label.clone() };
            return compose(text_color, custom.as_deref(), &title, None);
        }
        if let Action::Clock | Action::Date = cfg.action {
            let t = crate::clock::now();
            let text = if cfg.action == Action::Clock { crate::clock::clock_text(t) } else { crate::clock::date_text(t) };
            let title = if cfg.label.is_empty() { text } else { format!("{text}\n{}", cfg.label) };
            return compose(text_color, custom.as_deref(), &title, None);
        }
        if let Action::Dial { control, .. } = cfg.action {
            let (value, _) = self.dial_value(control, ctx);
            let title = if cfg.label.is_empty() { &value } else { &cfg.label };
            let image = custom.or_else(|| self.builtin_icon(&cfg.action, !title.is_empty(), tiled));
            return compose(cfg.color, image.as_deref(), title, None);
        }
        let Action::Plugin { uuid, .. } = &cfg.action else {
            let image = custom.or_else(|| self.auto_icon(&cfg.action)).or_else(|| self.builtin_icon(&cfg.action, !cfg.label.is_empty(), tiled));
            return compose(cfg.color, image.as_deref(), &cfg.label, None);
        };
        let o = self.overlay(ctx);
        let cat = self.catalog();
        let state_img = cat.action(uuid).and_then(|(_, a)| a.states.get(o.state).or(a.states.first()).cloned().flatten().or(a.icon.clone()));
        let image = o.image.clone().or(custom).or_else(|| state_img.and_then(|p| self.icon(&p)));
        let title = if cfg.label.is_empty() { o.title.clone().unwrap_or_default() } else { cfg.label.clone() };
        compose(cfg.color, image.as_deref(), &title, o.flash)
    }

    /// What a dial shows as text and as a bar (0..=1); empty and None while unknown.
    fn dial_value(&self, control: DialControl, ctx: &str) -> (String, Option<f32>) {
        let percent = |v: u8| (format!("{v}%"), Some(v as f32 / 100.));
        let (dev, page, _) = parse_context(ctx).unwrap_or_default();
        let levels = *self.levels.lock().unwrap();
        match control {
            DialControl::Volume => match levels.volume {
                Some((v, true)) => ("Muted".into(), Some(v as f32 / 100.)),
                Some((v, false)) => percent(v),
                None => Default::default(),
            },
            DialControl::ScreenBrightness => levels.screen.map(percent).unwrap_or_default(),
            DialControl::DeckBrightness => percent(self.profile(&dev).brightness),
            DialControl::Pages => {
                let n = self.profile(&dev).pages.len().max(1);
                (format!("{} / {n}", page + 1), Some((page + 1) as f32 / n as f32))
            }
            DialControl::Media | DialControl::Keys => Default::default(),
        }
    }

    /// A dial's part of the LCD strip: the whole width for a dial action, else the key face centred.
    pub fn render_strip(&self, cfg: Option<&KeyCfg>, ctx: &str, w: u32, h: u32) -> RgbImage {
        let Some((cfg, control)) = cfg.and_then(|c| if let Action::Dial { control, .. } = c.action { Some((c, control)) } else { None }) else {
            let mut seg = RgbImage::new(w, h);
            image::imageops::replace(&mut seg, &self.render_cfg(cfg, ctx, h), (w.saturating_sub(h) / 2) as i64, 0);
            return seg;
        };
        let (value, level) = self.dial_value(control, ctx);
        let muted = control == DialControl::Volume && self.levels.lock().unwrap().volume.is_some_and(|v| v.1);
        let glyph = if muted { Action::Hotkey { keys: "mute".into() } } else { cfg.action.clone() };
        let icon = cfg.icon.as_deref().and_then(|p| self.icon(Path::new(p))).or_else(|| self.builtin_icon(&glyph, false, false));
        let (dev, page, _) = parse_context(ctx).unwrap_or_default();
        let title = match control {
            _ if !cfg.label.is_empty() => cfg.label.clone(),
            DialControl::Pages => self.profile(&dev).pages.get(page).map(|p| p.name.clone()).unwrap_or_default(),
            c => c.name().into(),
        };
        let accent = match icons::tile(&cfg.action) {
            // Brighter than the tile so the thin bar stands out on black.
            Some((c, _)) if !muted => [c >> 16, c >> 8, c].map(|v| ((v & 0xff) * 3 / 2).min(255) as u8),
            _ => [130; 3],
        };
        let color = if cfg.color == crate::profile::DEFAULT_COLOR { [0; 3] } else { cfg.color };
        if let Some(m) = self.media.lock().unwrap().clone().filter(|_| control == DialControl::Media) {
            // A title or picture set by the user wins over the artist and the cover.
            let small = if cfg.label.is_empty() { &m.track.artist } else { &cfg.label };
            let cover = m.cover.filter(|_| cfg.icon.is_none()).or(icon);
            return render::media_face(color, cover.as_deref(), &m.track.title, small, m.track.playing, w, h);
        }
        render::dial_face(&render::DialFace { color, accent, icon: icon.as_deref(), title: &title, value: &value, level }, w, h)
    }

    /// The piece of the profile's wallpaper behind key `ctx`, or None (no wallpaper, side keys
    /// of decks with separate key screens).
    fn wallpaper_tile(&self, ctx: &str, size: u32) -> Option<RgbImage> {
        let (dev, _, index) = parse_context(ctx)?;
        let p = self.profile(&dev);
        p.background.as_deref().filter(|s| !s.trim().is_empty())?;
        let lcd = self.layout(&dev).and_then(|l| l.lcd).map(|l| l.fitted(p.lcd_fit));
        if index >= p.cols * p.rows + if lcd.is_some() { p.strip } else { 0 } {
            return None;
        }
        let full = self.wallpaper_canvas(&dev, size)?;
        let Some(l) = lcd else {
            let (c, r) = ((index % p.cols) as u32, (index / p.cols) as u32);
            return Some(full.crop_imm(c * size, r * size, size, size).to_rgb8());
        };
        let (x, y, e) = l.key_rect(index, p.cols, p.rows);
        let tile = full.crop_imm(x, y, e, e).to_rgb8();
        Some(if size == e { tile } else { image::imageops::resize(&tile, size, size, image::imageops::FilterType::Triangle) })
    }

    /// Built-in action glyph (cached).
    fn builtin_icon(&self, a: &Action, raised: bool, tiled: bool) -> Option<Arc<DynamicImage>> {
        let body = icons::builtin(a)?;
        let key = format!("glyph{raised}{tiled}{:?}{body}", icons::tile(a));
        let mut cache = self.auto_icons.lock().unwrap();
        cache.entry(key).or_insert_with(|| icons::action_image(a, raised, tiled).map(Arc::new)).clone()
    }

    /// The action's default picture; starts loading it in the background on first use.
    fn auto_icon(&self, a: &Action) -> Option<Arc<DynamicImage>> {
        let src = icons::source(a)?;
        let key = format!("{src:?}");
        let mut cache = self.auto_icons.lock().unwrap();
        if let Some(hit) = cache.get(&key) {
            return hit.clone();
        }
        cache.insert(key.clone(), None);
        let dir = self.path.as_ref().map_or_else(|| std::env::temp_dir().join("opendeckos"), |p| p.with_file_name("icon-cache"));
        let (cache, version, changed) = (self.auto_icons.clone(), self.version.clone(), self.changed.clone());
        std::thread::spawn(move || {
            if let Some(img) = icons::fetch(&src, &dir) {
                cache.lock().unwrap().insert(key, Some(Arc::new(icons::padded(img))));
                version.fetch_add(1, Ordering::SeqCst);
                let _ = changed.send(());
            }
        });
        None
    }

    pub fn render_key(&self, dev: &str, page: usize, index: usize, size: u32) -> RgbImage {
        let p = self.profile(dev);
        self.render_cfg(p.key(page, index), &context(dev, page, index), size)
    }

    pub fn token_ok(&self, given: &str) -> bool {
        // constant-time compare
        let (a, b) = (self.token.as_bytes(), given.as_bytes());
        a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wallpaper_shows_through_plain_keys() {
        let file = std::env::temp_dir().join(format!("odos-wp-{}.png", std::process::id()));
        // Left half red, right half blue.
        image::RgbImage::from_fn(100, 60, |x, _| image::Rgb(if x < 50 { [255, 0, 0] } else { [0, 0, 255] })).save(&file).unwrap();
        let mut p = Profile::default();
        p.background = Some(file.to_string_lossy().into_owned());
        p.pages[0].keys.retain(|k| k.index != 0 && k.index != 4);
        p.pages[0].keys.push(KeyCfg { index: 4, label: String::new(), color: [0, 0, 0], icon: None, action: Action::None });
        p.pages[0].keys.retain(|k| k.index != 2);
        p.pages[0].keys.push(KeyCfg { index: 2, label: String::new(), color: [0, 200, 0], icon: None, action: Action::None });
        let h = Host::new(p, "t".into());
        let px = |i| h.render_key("", 0, i, 20).get_pixel(10, 10).0;
        assert_eq!(px(0), [255, 0, 0], "empty key, left: wallpaper");
        assert_eq!(px(4), [0, 0, 255], "plain key, right: wallpaper");
        assert_eq!(px(2), [0, 200, 0], "coloured key keeps its colour");
        let _ = std::fs::remove_file(file);
    }
    #[test]
    fn wallpaper_follows_one_screen_keys() {
        let dir = std::env::temp_dir().join(format!("odk-lcd-{}", std::process::id()));
        let file = dir.join("wp.png");
        std::fs::create_dir_all(&dir).unwrap();
        // 100x50 screen, left 60 px red, rest blue. Key 0 at x 0..10, key 1 at x 60..70.
        image::RgbImage::from_fn(100, 50, |x, _| image::Rgb(if x < 60 { [255, 0, 0] } else { [0, 0, 255] })).save(&file).unwrap();
        let h = Host::new(Profile::default(), "t".into()).with_path(dir.join("p.json"));
        let lcd = crate::device::Lcd { w: 100, h: 50, x0: 5, y0: 5, dx: 60, dy: 20, key: 10, side: 10 };
        h.add_device("D", Layout { cols: 2, rows: 1, strip: 1, dials: 0, lcd: Some(lcd) });
        let mut p = h.profile("D");
        p.background = Some(file.to_string_lossy().into_owned());
        p.pages[0].keys.clear();
        h.set_profile("D", p).unwrap();
        let px = |i| h.render_key("D", 0, i, 10).get_pixel(5, 5).0;
        assert_eq!(px(0), [255, 0, 0]);
        assert_eq!(px(1), [0, 0, 255], "second key sits past the gap");
        assert_eq!(h.wallpaper_canvas("D", 10).unwrap().width(), 100);
        // Spread columns 50 px less: key 1 now cut from the red half.
        let mut p = h.profile("D");
        p.lcd_fit = [0, 0, -50, 0, 0];
        h.set_profile("D", p).unwrap();
        assert_eq!(h.render_key("D", 0, 1, 10).get_pixel(5, 5).0, [255, 0, 0]);
        // Key picture 40 px: key 1 is cut from x 45..85, across the red/blue edge, and scaled down.
        let mut p = h.profile("D");
        p.lcd_fit = [0, 0, 0, 0, 30];
        h.set_profile("D", p).unwrap();
        let k = h.render_key("D", 0, 1, 10);
        assert_eq!((k.get_pixel(0, 5).0, k.get_pixel(9, 5).0), ([255, 0, 0], [0, 0, 255]), "key 1 now spans the red/blue edge");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn page_switching() {
        let h = Host::new(Profile::default(), "t".into());
        assert_eq!(h.page(""), 0);
        h.press("", 14);
        assert_eq!(h.page(""), 1);
        assert_eq!(h.state("").page_name, "More");
        h.press("", 14);
        assert_eq!(h.page(""), 0);
        h.press("", 3); // unmapped: no-op
    }
    #[test]
    fn set_profile_persists_and_validates() {
        let dir = std::env::temp_dir().join(format!("odk-{}", std::process::id()));
        let path = dir.join("p.json");
        let h = Host::new(Profile::default(), "t".into()).with_path(path.clone());
        h.set_profile("", Profile { name: "Edited".into(), ..Profile::default() }).unwrap();
        assert_eq!(Profile::load(&path).unwrap().name, "Edited");
        assert!(h.set_profile("", Profile { cols: 0, ..Profile::default() }).is_err());
        assert_eq!(h.profile("").name, "Edited");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn next_prev_wrap() {
        let mut p = Profile::default();
        p.pages[0].keys[0].action = crate::profile::Action::NextPage;
        p.pages[1].keys[0].action = crate::profile::Action::PrevPage;
        p.pages[1].keys[0].index = 0;
        let h = Host::new(p, "t".into());
        h.press("", 0); // page 0 -> 1
        assert_eq!(h.page(""), 1);
        h.press("", 0); // prev -> 0
        assert_eq!(h.page(""), 0);
        h.set_page("", 99); // ignored
        assert_eq!(h.page(""), 0);
    }
    #[test]
    fn brightness_keys() {
        let h = Host::new(Profile::default(), "t".into());
        h.add_device("D", Layout { cols: 5, rows: 3, strip: 0, dials: 0, lcd: None });
        for dev in ["", "D"] {
            let mut p = h.profile(dev);
            p.pages[0].keys[0].action = Action::Brightness { delta: 10 };
            p.pages[0].keys[1].action = Action::Brightness { delta: -10 };
            h.set_profile(dev, p).unwrap();
        }
        h.press("D", 0);
        assert_eq!((h.profile("D").brightness, h.profile("").brightness), (80, 70));
        (0..5).for_each(|_| h.press("D", 0));
        assert_eq!(h.profile("D").brightness, 100);
        (0..20).for_each(|_| h.press("D", 1));
        assert_eq!(h.profile("D").brightness, MIN_BRIGHTNESS, "never black");
        // From the remote deck: changes the connected decks.
        h.set_devices(vec!["D".into()]);
        h.press("", 0);
        assert_eq!((h.profile("D").brightness, h.profile("").brightness), (MIN_BRIGHTNESS + 10, 70));
    }
    #[test]
    fn dial_actions_take_the_whole_dial() {
        let h = Host::new(Profile::default(), "t".into());
        // Stream Deck +: 8 keys, dials at 8..20.
        let lay = Layout { cols: 4, rows: 2, strip: 12, dials: 4, lcd: None };
        h.add_device("D", lay);
        assert_eq!((lay.dial_part(7), lay.dial_part(8), lay.dial_part(12), lay.dial_part(19), lay.dial_part(20)), (None, Some((9, 0)), Some((12, 1)), Some((18, 2)), None));
        let dial = |index, control, keys: [&str; 3]| KeyCfg { index, label: String::new(), color: crate::profile::DEFAULT_COLOR, icon: None, action: Action::Dial { control, keys: keys.map(String::from) } };
        let mut p = h.profile("D");
        p.add_page("Two");
        p.pages[0].keys = vec![dial(9, DialControl::DeckBrightness, [""; 3]), dial(12, DialControl::Pages, [""; 3]), dial(15, DialControl::Keys, ["ctrl+z", "", "ctrl+y"]), dial(18, DialControl::Volume, [""; 3])];
        // A leftover turn key loses against the dial action.
        p.pages[0].keys.push(KeyCfg { action: Action::Brightness { delta: -50 }, ..dial(10, DialControl::Volume, [""; 3]) });
        h.set_profile("D", p.clone()).unwrap();
        assert_eq!(serde_json::from_str::<Profile>(&serde_json::to_string(&p).unwrap()).unwrap(), p);
        h.press("D", 10);
        assert_eq!(h.profile("D").brightness, 75);
        h.press("D", 8);
        assert_eq!(h.profile("D").brightness, 70);
        h.press("D", 9);
        assert_eq!(h.profile("D").brightness, MIN_BRIGHTNESS);
        h.press("D", 9);
        assert_eq!(h.profile("D").brightness, 100);
        let keys = |k| match h.action_at("D", 0, k) { Some((Action::Hotkey { keys }, _)) => keys, a => panic!("{a:?}") };
        assert_eq!((keys(14), keys(15), keys(16)), ("ctrl+z".into(), String::new(), "ctrl+y".into()));
        assert_eq!((keys(17), keys(18), keys(19)), ("volumedown".into(), "mute".into(), "volumeup".into()));
        // The strip follows the levels, but only a shown dial makes them be read.
        assert!(!h.shows_dial(DialControl::Volume), "not connected");
        h.set_devices(vec!["D".into()]);
        assert!(h.shows_dial(DialControl::Volume) && !h.shows_dial(DialControl::Media));
        let strip = || { let p = h.profile("D"); h.render_strip(p.key(0, 18), &context("D", 0, 18), 200, 100) };
        let unknown = strip();
        h.update_levels(|l| l.volume = Some((40, false)));
        let known = strip();
        h.update_levels(|l| l.volume = Some((40, true)));
        assert!(unknown.dimensions() == (200, 100) && unknown != known && known != strip());
        // The Media dial shows the track and its cover.
        p.pages[0].keys[0] = dial(9, DialControl::Media, [""; 3]);
        h.set_profile("D", p.clone()).unwrap();
        let strip = || { let p = h.profile("D"); h.render_strip(p.key(0, 9), &context("D", 0, 9), 200, 100) };
        let idle = strip();
        let red = Arc::new(DynamicImage::ImageRgb8(RgbImage::from_pixel(144, 144, image::Rgb([255, 0, 0]))));
        let mut m = Media { track: crate::media::Track { title: "Song".into(), playing: true, ..Default::default() }, cover: None };
        h.set_media(Some(m.clone()));
        let titled = strip();
        m.cover = Some(red);
        h.set_media(Some(m.clone()));
        assert!(idle != titled && strip().get_pixel(44, 50).0 == [255, 0, 0]);
        m.track.playing = false;
        h.set_media(Some(m));
        assert!(strip().get_pixel(20, 20).0[0] < 150, "paused: dimmed");
        h.set_media(None);
        assert!(strip() == idle);
        h.press("D", 13);
        assert_eq!(h.page("D"), 1, "turned to the next page");
        p.pages[0].keys = vec![dial(9, DialControl::Keys, ["ctrl+", "", ""])];
        assert!(p.validate().is_err());
    }
    #[test]
    fn app_pages() {
        let mut p = Profile::default();
        p.pages[1].apps = vec!["com.microsoft.VSCode".into()];
        let h = Host::new(p, "t".into());
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        h.app_focus(&ids(&["Code", "com.microsoft.vscode"]));
        assert_eq!(h.page(""), 1);
        h.app_focus(&ids(&["Safari"]));
        assert_eq!(h.page(""), 0, "back to the page shown before");
        h.app_focus(&ids(&["Finder"]));
        assert_eq!(h.page(""), 0);
    }
    #[test]
    fn device_profiles() {
        let dir = std::env::temp_dir().join(format!("odk-dev-{}", std::process::id()));
        let h = Host::new(Profile::default(), "t".into()).with_path(dir.join("p.json"));
        let lay = Layout { cols: 3, rows: 1, strip: 3, dials: 1, lcd: None };
        h.add_device("Ulanzi AU05", lay);
        let p = h.profile("Ulanzi AU05");
        assert_eq!((p.cols, p.rows, p.strip, p.pages.len()), (3, 1, 3, 1));
        assert!(dir.join("devices/Ulanzi-AU05.json").exists());
        assert_eq!(h.decks(), vec!["".to_string(), "Ulanzi AU05".to_string()]);
        // Each deck pages on its own.
        h.press("", 14);
        assert_eq!((h.page(""), h.page("Ulanzi AU05")), (1, 0));
        // Reload from disk keeps the edit.
        let mut e = h.profile("Ulanzi AU05");
        e.name = "Edited".into();
        h.set_profile("Ulanzi AU05", e).unwrap();
        let h2 = Host::new(Profile::default(), "t".into()).with_path(dir.join("p.json"));
        h2.add_device("Ulanzi AU05", lay);
        assert_eq!(h2.profile("Ulanzi AU05").name, "Edited");
        // A profile saved sideways is turned to the hardware's shape (upright AU05).
        let h3 = Host::new(Profile::default(), "t".into()).with_path(dir.join("p.json"));
        h3.add_device("Ulanzi AU05", Layout { cols: 1, rows: 3, strip: 3, dials: 1, lcd: None });
        let p = h3.profile("Ulanzi AU05");
        assert_eq!((p.cols, p.rows, p.name.as_str()), (1, 3, "Edited"));
        assert_eq!(parse_context(&context("Ulanzi AU05", 2, 5)), Some(("Ulanzi AU05".into(), 2, 5)));
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn profiles_and_app_switching() {
        let dir = std::env::temp_dir().join(format!("odk-prof-{}", std::process::id()));
        let lay = Layout { cols: 5, rows: 3, strip: 3, dials: 0, lcd: None };
        // An old one-profile device file still loads.
        std::fs::create_dir_all(dir.join("devices")).unwrap();
        Profile { name: "Old".into(), ..Profile::default() }.save(&dir.join("devices/Deck.json")).unwrap();
        let h = Host::new(Profile::default(), "t".into()).with_path(dir.join("p.json"));
        h.add_device("Deck", lay);
        assert_eq!(h.profiles("Deck"), (vec!["Old".to_string()], 0));
        // A second profile bound to an app.
        assert_eq!(h.add_profile("Deck", "Code"), Some(1));
        let mut code = h.profile("Deck");
        code.apps = vec!["com.microsoft.VSCode".into()];
        h.set_profile("Deck", code).unwrap();
        h.select_profile("Deck", 0);
        h.press("Deck", 14); // page 1 of "Old"
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        h.app_focus(&ids(&["Code", "com.microsoft.vscode"]));
        assert_eq!((h.profiles("Deck").1, h.page("Deck")), (1, 0));
        // Saved file keeps the profile the user picked, not the app's.
        assert_eq!(DeviceFile::load(&dir.join("devices/Deck.json")).unwrap().active, 0);
        h.app_focus(&ids(&["Finder"]));
        assert_eq!(h.profiles("Deck").1, 0, "back to the profile shown before");
        // Switch-profile action, by name.
        let mut old = h.profile("Deck");
        old.pages[0].keys.push(KeyCfg { index: 3, label: String::new(), color: [0; 3], icon: None, action: Action::SwitchProfile { profile: "code".into() } });
        h.set_profile("Deck", old).unwrap();
        h.press("Deck", 3);
        assert_eq!(h.profiles("Deck").1, 1);
        assert!(h.remove_profile("Deck", 1));
        assert!(!h.remove_profile("Deck", 0), "never the last profile");
        assert_eq!(h.add_profile("", "x"), None, "remote deck has one profile");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn token() {
        let h = Host::new(Profile::default(), "abc".into());
        assert!(h.token_ok("abc"));
        assert!(!h.token_ok("abd"));
        assert!(!h.token_ok("ab"));
    }
    #[test]
    fn plugin_title_overlay() {
        let mut p = Profile::default();
        p.pages[0].keys[0].action = Action::Plugin { uuid: "x.y.z".into(), settings: serde_json::json!({}) };
        p.pages[0].keys[0].label = String::new();
        let h = Host::new(p, "t".into());
        assert!(!h.send_plugin(Cmd::KeyDown("p0k0".into())), "no runtime: not delivered");
        h.press("", 0); // plugin key without runtime: no panic, no page change
        assert_eq!(h.page(""), 0);
        h.update_overlay("p0k0", |o| o.title = Some("42".into()));
        assert_eq!(h.state("").keys[0].label, "42");
        assert!(h.set_key_settings("p0k0", serde_json::json!({"a": 1})));
        assert!(matches!(&h.profile("").pages[0].keys[0].action, Action::Plugin { settings, .. } if settings["a"] == 1));
        h.clear_overlay("p0k0");
        assert_eq!(h.state("").keys[0].label, "");
    }
}
