use crate::actions::{self, Outcome};
use crate::profile::Profile;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use tokio::sync::broadcast;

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
            changed: broadcast::channel(16).0,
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
                .map(|x| x.keys.iter().map(|k| KeyView { index: k.index, label: k.label.clone(), color: k.color }).collect())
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

    /// Show `n` on the deck(s). Ignored if the page does not exist.
    pub fn set_page(&self, n: usize) {
        if n < self.profile.lock().unwrap().pages.len() {
            *self.page.lock().unwrap() = n;
            self.notify();
        }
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
        let mut p = Profile::default();
        p.name = "Edited".into();
        h.set_profile(p).unwrap();
        assert_eq!(Profile::load(&path).unwrap().name, "Edited");
        let mut bad = Profile::default();
        bad.cols = 0;
        assert!(h.set_profile(bad).is_err());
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
    fn token() {
        let h = Host::new(Profile::default(), "abc".into());
        assert!(h.token_ok("abc"));
        assert!(!h.token_ok("abd"));
        assert!(!h.token_ok("ab"));
    }
}
