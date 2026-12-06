use crate::actions::{self, Outcome};
use crate::plugins::{Catalog, Cmd};
use crate::profile::{Action, KeyCfg, Profile};
use crate::render;
use image::{DynamicImage, RgbImage};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Stream Deck SDK "context": identifies one key position on one page.
pub fn context(page: usize, index: usize) -> String {
    format!("p{page}k{index}")
}

pub fn parse_context(ctx: &str) -> Option<(usize, usize)> {
    let (p, k) = ctx.strip_prefix('p')?.split_once('k')?;
    Some((p.parse().ok()?, k.parse().ok()?))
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

pub struct Host {
    pub token: String,
    path: Option<std::path::PathBuf>,
    profile: Mutex<Profile>,
    page: Mutex<usize>,
    devices: Mutex<Vec<String>>,
    /// Bumped whenever the visible state changes; the hardware loop redraws on change.
    pub version: AtomicU64,
    pub changed: broadcast::Sender<()>,
    overlays: Mutex<HashMap<String, Overlay>>,
    catalog: Mutex<Arc<Catalog>>,
    icons: Mutex<HashMap<PathBuf, Option<Arc<DynamicImage>>>>,
    plugin_tx: OnceLock<UnboundedSender<Cmd>>,
    /// Plugin keys currently held: key index -> context at press time.
    held: Mutex<HashMap<usize, String>>,
    /// Port of the Stream Deck SDK WebSocket (plugins and property inspectors), once started.
    pub plugin_port: OnceLock<u16>,
    /// Set while an app-bound page is shown automatically: the page to go back to afterwards.
    app_return: Mutex<Option<usize>>,
}

impl Host {
    pub fn new(profile: Profile, token: String) -> Self {
        Host {
            token,
            path: None,
            profile: Mutex::new(profile),
            page: Mutex::new(0),
            devices: Mutex::new(vec![]),
            version: AtomicU64::new(1),
            changed: broadcast::channel(64).0,
            overlays: Mutex::new(HashMap::new()),
            catalog: Mutex::new(Arc::new(Catalog::default())),
            icons: Mutex::new(HashMap::new()),
            plugin_tx: OnceLock::new(),
            held: Mutex::new(HashMap::new()),
            plugin_port: OnceLock::new(),
            app_return: Mutex::new(None),
        }
    }

    /// Where `set_profile` persists changes.
    pub fn with_path(mut self, path: std::path::PathBuf) -> Self {
        self.path = Some(path);
        self
    }

    /// Validate, persist and apply a new profile.
    pub fn set_profile(&self, p: Profile) -> Result<(), String> {
        p.validate()?;
        if let Some(path) = &self.path {
            p.save(path).map_err(|e| format!("save failed: {e}"))?;
        }
        let pages = p.pages.len();
        *self.profile.lock().unwrap() = p;
        let mut page = self.page.lock().unwrap();
        if *page >= pages {
            *page = 0;
        }
        drop(page);
        let mut ret = self.app_return.lock().unwrap();
        if ret.is_some_and(|r| r >= pages) {
            *ret = Some(0);
        }
        drop(ret);
        self.notify();
        Ok(())
    }

    pub fn profile(&self) -> Profile {
        self.profile.lock().unwrap().clone()
    }

    pub fn page(&self) -> usize {
        *self.page.lock().unwrap()
    }

    pub fn set_devices(&self, names: Vec<String>) {
        let mut d = self.devices.lock().unwrap();
        if *d != names {
            *d = names;
            drop(d);
            self.notify();
        }
    }

    fn notify(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
        let _ = self.changed.send(());
    }

    pub fn state(&self) -> State {
        let p = self.profile.lock().unwrap();
        let page = (*self.page.lock().unwrap()).min(p.pages.len().saturating_sub(1));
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
                                label = self.overlay(&context(page, k.index)).title.unwrap_or_default();
                            }
                            KeyView { index: k.index, label, color: k.color }
                        })
                        .collect()
                })
                .unwrap_or_default(),
            devices: self.devices.lock().unwrap().clone(),
        }
    }

    /// Handle a key press from hardware or a remote client.
    pub fn press(&self, key: usize) {
        let action = {
            let p = self.profile.lock().unwrap();
            p.key(self.page(), key).map(|k| k.action.clone())
        };
        let Some(action) = action else { return };
        if let Action::Plugin { .. } = action {
            let ctx = context(self.page(), key);
            self.held.lock().unwrap().insert(key, ctx.clone());
            self.send_plugin(Cmd::KeyDown(ctx));
            return;
        }
        match actions::run(&action) {
            Ok(Outcome::SwitchPage(n)) => self.set_page(n),
            Ok(Outcome::NextPage) => {
                let max = self.profile.lock().unwrap().pages.len().max(1);
                self.set_page((self.page() + 1) % max);
            }
            Ok(Outcome::PrevPage) => {
                let max = self.profile.lock().unwrap().pages.len().max(1);
                self.set_page((self.page() + max - 1) % max);
            }
            Ok(Outcome::Done) => {}
            Err(e) => eprintln!("action failed: {e:#}"),
        }
    }

    /// Key released (plugins get `keyUp`; built-in actions fire on press).
    /// Uses the context from the press, so the right plugin gets keyUp even if the page changed meanwhile.
    pub fn release(&self, key: usize) {
        if let Some(ctx) = self.held.lock().unwrap().remove(&key) {
            self.send_plugin(Cmd::KeyUp(ctx));
        }
    }

    /// Show `n` on the deck(s). Ignored if the page does not exist.
    pub fn set_page(&self, n: usize) {
        if n < self.profile.lock().unwrap().pages.len() {
            *self.page.lock().unwrap() = n;
            self.notify();
        }
    }

    /// The frontmost app changed: show its page (`Page::apps`), or go back to the page
    /// that was showing before an app page took over.
    pub fn app_focus(&self, ids: &[String]) {
        let target = self.profile.lock().unwrap().page_for_app(ids);
        let mut ret = self.app_return.lock().unwrap();
        match target {
            Some(t) => {
                ret.get_or_insert(self.page());
                if self.page() != t {
                    self.set_page(t);
                }
            }
            None => {
                if let Some(r) = ret.take() {
                    self.set_page(r);
                }
            }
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
        let Some((page, index)) = parse_context(ctx) else { return false };
        let mut p = self.profile.lock().unwrap();
        let Some(k) = p.pages.get_mut(page).and_then(|pg| pg.keys.iter_mut().find(|k| k.index == index)) else { return false };
        let Action::Plugin { settings: s, .. } = &mut k.action else { return false };
        if *s == settings {
            return true;
        }
        *s = settings;
        if let Some(path) = &self.path {
            if let Err(e) = p.save(path) {
                eprintln!("saving plugin settings failed: {e:#}");
            }
        }
        drop(p);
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
        let Some(cfg) = cfg else { return render::render_key(None, size) };
        let custom = cfg.icon.as_deref().and_then(|p| self.icon(Path::new(p)));
        let Action::Plugin { uuid, .. } = &cfg.action else {
            return render::compose(cfg.color, custom.as_deref(), &cfg.label, None, size);
        };
        let o = self.overlay(ctx);
        let cat = self.catalog();
        let state_img = cat.action(uuid).and_then(|(_, a)| a.states.get(o.state).or(a.states.first()).cloned().flatten().or(a.icon.clone()));
        let image = o.image.clone().or(custom).or_else(|| state_img.and_then(|p| self.icon(&p)));
        let title = if cfg.label.is_empty() { o.title.clone().unwrap_or_default() } else { cfg.label.clone() };
        render::compose(cfg.color, image.as_deref(), &title, o.flash, size)
    }

    pub fn render_key(&self, page: usize, index: usize, size: u32) -> RgbImage {
        let p = self.profile();
        self.render_cfg(p.key(page, index), &context(page, index), size)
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
    fn page_switching() {
        let h = Host::new(Profile::default(), "t".into());
        assert_eq!(h.page(), 0);
        h.press(14);
        assert_eq!(h.page(), 1);
        assert_eq!(h.state().page_name, "More");
        h.press(14);
        assert_eq!(h.page(), 0);
        h.press(3); // unmapped: no-op
    }
    #[test]
    fn set_profile_persists_and_validates() {
        let dir = std::env::temp_dir().join(format!("odk-{}", std::process::id()));
        let path = dir.join("p.json");
        let h = Host::new(Profile::default(), "t".into()).with_path(path.clone());
        h.set_profile(Profile { name: "Edited".into(), ..Profile::default() }).unwrap();
        assert_eq!(Profile::load(&path).unwrap().name, "Edited");
        assert!(h.set_profile(Profile { cols: 0, ..Profile::default() }).is_err());
        assert_eq!(h.profile().name, "Edited");
        let _ = std::fs::remove_dir_all(dir);
    }
    #[test]
    fn next_prev_wrap() {
        let mut p = Profile::default();
        p.pages[0].keys[0].action = crate::profile::Action::NextPage;
        p.pages[1].keys[0].action = crate::profile::Action::PrevPage;
        p.pages[1].keys[0].index = 0;
        let h = Host::new(p, "t".into());
        h.press(0); // page 0 -> 1
        assert_eq!(h.page(), 1);
        h.press(0); // prev -> 0
        assert_eq!(h.page(), 0);
        h.set_page(99); // ignored
        assert_eq!(h.page(), 0);
    }
    #[test]
    fn app_pages() {
        let mut p = Profile::default();
        p.pages[1].apps = vec!["com.microsoft.VSCode".into()];
        let h = Host::new(p, "t".into());
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        h.app_focus(&ids(&["Code", "com.microsoft.vscode"]));
        assert_eq!(h.page(), 1);
        h.app_focus(&ids(&["Safari"]));
        assert_eq!(h.page(), 0, "back to the page shown before");
        h.app_focus(&ids(&["Finder"]));
        assert_eq!(h.page(), 0);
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
        h.press(0); // plugin key without runtime: no panic, no page change
        assert_eq!(h.page(), 0);
        h.update_overlay("p0k0", |o| o.title = Some("42".into()));
        assert_eq!(h.state().keys[0].label, "42");
        assert!(h.set_key_settings("p0k0", serde_json::json!({"a": 1})));
        assert!(matches!(&h.profile().pages[0].keys[0].action, Action::Plugin { settings, .. } if settings["a"] == 1));
        h.clear_overlay("p0k0");
        assert_eq!(h.state().keys[0].label, "");
    }
}
