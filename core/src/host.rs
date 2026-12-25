use crate::actions::{self, Outcome};
use crate::profile::Profile;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
    pub strip_touch: bool,
    pub dials: usize,
    pub lcd: bool,
    pub knobs: Vec<KeyView>,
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
    /// Remote decks connected right now.
    pub remotes: AtomicUsize,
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
            remotes: AtomicUsize::new(0),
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
            strip_touch: p.strip_touch,
            dials: p.dials,
            lcd: p.lcd,
            knobs: pg
                .map(|x| x.dials.iter().map(|d| KeyView { index: d.index, label: d.label.clone(), color: d.color }).collect())
                .unwrap_or_default(),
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
        if let Some(action) = action {
            self.run(&action);
        }
    }

    /// Handle a dial push (or a tap on its touch strip segment).
    pub fn press_dial(&self, dial: usize) {
        let action = self.profile.lock().unwrap().dial(self.page(), dial).map(|d| d.press.clone());
        if let Some(action) = action {
            self.run(&action);
        }
    }

    /// Handle a dial rotation; positive `ticks` are clockwise. The action runs once per detent.
    pub fn turn_dial(&self, dial: usize, ticks: i8) {
        let action = self.profile.lock().unwrap().dial(self.page(), dial).map(|d| if ticks < 0 { d.left.clone() } else { d.right.clone() });
        let Some(action) = action else { return };
        // A fast spin must not spawn an unbounded burst of commands.
        for _ in 0..ticks.unsigned_abs().min(8) {
            self.run(&action);
        }
    }

    /// Show the next (`delta` 1) or previous (-1) page, wrapping around.
    pub fn step_page(&self, delta: isize) {
        let max = self.profile.lock().unwrap().pages.len().max(1) as isize;
        self.set_page((self.page() as isize + delta).rem_euclid(max) as usize);
    }

    fn run(&self, action: &crate::profile::Action) {
        match actions::run(action) {
            Ok(Outcome::SwitchPage(n)) => self.set_page(n),
            Ok(Outcome::NextPage) => self.step_page(1),
            Ok(Outcome::PrevPage) => self.step_page(-1),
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
    fn dials() {
        let mut p = Profile::default();
        let dial = serde_json::json!({"index": 1, "press": {"type": "page", "page": 1}, "right": {"type": "next_page"}});
        p.pages[0].dials.push(serde_json::from_value(dial).unwrap());
        let h = Host::new(p, "t".into());
        h.turn_dial(1, -1); // left unmapped: no-op
        h.press_dial(0); // unmapped
        assert_eq!(h.page(), 0);
        h.press_dial(1);
        assert_eq!(h.page(), 1);
        h.set_page(0);
        h.turn_dial(1, 1);
        assert_eq!(h.page(), 1);
    }
    #[test]
    fn token() {
        let h = Host::new(Profile::default(), "abc".into());
        assert!(h.token_ok("abc"));
        assert!(!h.token_ok("abd"));
        assert!(!h.token_ok("ab"));
    }
}
