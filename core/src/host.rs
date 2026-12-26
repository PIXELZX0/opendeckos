use crate::actions::{self, Outcome};
use crate::plugins::{Catalog, Cmd};
use crate::profile::{MAX_STRIP, MIN_BRIGHTNESS, app_matches, Action, DeviceFile, KeyCfg, Page, Profile};
use crate::{icons, render};
use image::{DynamicImage, RgbImage};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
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
        let Some(action) = self.profile(dev).key(page, key).map(|k| k.action.clone()) else { return };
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
                crate::hotkey::send_phase(&hk, crate::hotkey::Phase::Down)?;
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
