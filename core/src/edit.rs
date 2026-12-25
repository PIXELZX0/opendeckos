//! Profile editing operations shared by every editor (GPUI, web). Pure and tested.
use crate::profile::{Action, DialCfg, KeyCfg, Page, Profile};

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub page: usize,
    /// `None` when the page name itself matched.
    pub key: Option<usize>,
    pub title: String,
    pub detail: String,
}

/// Layout of a physical deck, for one-click setup in the editors.
pub struct Preset {
    pub name: &'static str,
    pub cols: usize,
    pub rows: usize,
    pub strip: usize,
    pub strip_touch: bool,
    pub dials: usize,
    pub lcd: bool,
}

const P: Preset = Preset { name: "", cols: 5, rows: 3, strip: 0, strip_touch: false, dials: 0, lcd: false };

pub const PRESETS: &[Preset] = &[
    Preset { name: "15 keys (MK.2)", ..P },
    Preset { name: "Mini", cols: 3, rows: 2, ..P },
    Preset { name: "XL", cols: 8, rows: 4, ..P },
    Preset { name: "+", cols: 4, rows: 2, dials: 4, lcd: true, ..P },
    Preset { name: "+ XL", cols: 9, rows: 4, dials: 6, lcd: true, ..P },
    Preset { name: "Neo", cols: 4, rows: 2, strip: 2, strip_touch: true, ..P },
    Preset { name: "Pedal", cols: 3, rows: 1, ..P },
    Preset { name: "Studio", cols: 16, rows: 2, dials: 2, ..P },
    Preset { name: "HSV293S", strip: 3, ..P },
];

/// Human-readable one-liner for an action.
pub fn describe(a: &Action, pages: &[Page]) -> String {
    match a {
        Action::None => "No action".into(),
        Action::OpenUrl { url } => format!("Open {url}"),
        Action::Run { command } => format!("Run {command}"),
        Action::Hotkey { keys } => format!("Hotkey {keys}"),
        Action::Page { page } => format!("Go to page {}", pages.get(*page).map(|p| p.name.as_str()).unwrap_or("?")),
        Action::NextPage => "Next page".into(),
        Action::PrevPage => "Previous page".into(),
    }
}

impl Profile {
    /// Change the layout. Key and dial assignments are kept, even if now off-screen.
    pub fn apply_preset(&mut self, p: &Preset) {
        (self.cols, self.rows, self.strip, self.strip_touch, self.dials, self.lcd) = (p.cols, p.rows, p.strip, p.strip_touch, p.dials, p.lcd);
    }

    /// Insert or replace the dial with the same index.
    pub fn set_dial(&mut self, page: usize, dial: DialCfg) {
        if let Some(pg) = self.pages.get_mut(page) {
            pg.dials.retain(|d| d.index != dial.index);
            pg.dials.push(dial);
            pg.dials.sort_by_key(|d| d.index);
        }
    }

    pub fn remove_dial(&mut self, page: usize, index: usize) {
        if let Some(pg) = self.pages.get_mut(page) {
            pg.dials.retain(|d| d.index != index);
        }
    }

    pub fn add_page(&mut self, name: &str) -> usize {
        self.pages.push(Page { name: name.into(), keys: vec![], dials: vec![] });
        self.pages.len() - 1
    }

    /// Remove a page (never the last one). Links to it are cleared; later links shift down.
    pub fn remove_page(&mut self, idx: usize) -> bool {
        if self.pages.len() <= 1 || idx >= self.pages.len() {
            return false;
        }
        self.pages.remove(idx);
        for pg in &mut self.pages {
            for a in pg.actions_mut() {
                if let Action::Page { page } = a {
                    if *page == idx {
                        *a = Action::None;
                    } else if *page > idx {
                        *page -= 1;
                    }
                }
            }
        }
        true
    }

    /// Move page `from` to position `to`, keeping page links pointing at the same pages.
    pub fn move_page(&mut self, from: usize, to: usize) -> bool {
        let n = self.pages.len();
        if from >= n || to >= n || from == to {
            return false;
        }
        let remap = |old: usize| -> usize {
            if old == from {
                to
            } else if from < to && old > from && old <= to {
                old - 1
            } else if from > to && old >= to && old < from {
                old + 1
            } else {
                old
            }
        };
        let page = self.pages.remove(from);
        self.pages.insert(to, page);
        for pg in &mut self.pages {
            for a in pg.actions_mut() {
                if let Action::Page { page } = a {
                    *page = remap(*page);
                }
            }
        }
        true
    }

    /// Insert or replace the key with the same index.
    pub fn set_key(&mut self, page: usize, key: KeyCfg) {
        if let Some(pg) = self.pages.get_mut(page) {
            pg.keys.retain(|k| k.index != key.index);
            pg.keys.push(key);
            pg.keys.sort_by_key(|k| k.index);
        }
    }

    pub fn remove_key(&mut self, page: usize, index: usize) {
        if let Some(pg) = self.pages.get_mut(page) {
            pg.keys.retain(|k| k.index != index);
        }
    }

    /// Number of addressable positions on a page: grid plus strip.
    pub fn slots(&self) -> usize {
        self.cols * self.rows + self.strip
    }

    /// Case-insensitive search across page names, labels and action text.
    pub fn search(&self, query: &str) -> Vec<Hit> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return vec![];
        }
        let mut hits = vec![];
        for (pi, pg) in self.pages.iter().enumerate() {
            if pg.name.to_lowercase().contains(&q) {
                hits.push(Hit { page: pi, key: None, title: pg.name.clone(), detail: format!("Page · {} keys", pg.keys.len()) });
            }
            for k in &pg.keys {
                let detail = describe(&k.action, &self.pages);
                if k.label.to_lowercase().contains(&q) || detail.to_lowercase().contains(&q) {
                    let title = if k.label.is_empty() { format!("(key {})", k.index + 1) } else { k.label.replace('\n', " ") };
                    hits.push(Hit { page: pi, key: Some(k.index), title, detail: format!("{} · {}", pg.name, detail) });
                }
            }
        }
        hits
    }
}

pub fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

pub fn hex_color(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(i: usize, label: &str, a: Action) -> KeyCfg {
        KeyCfg { index: i, label: label.into(), color: [1, 2, 3], icon: None, action: a }
    }

    fn three_pages() -> Profile {
        let mut p = Profile::default();
        p.pages = vec![
            Page { name: "A".into(), keys: vec![key(0, "to-c", Action::Page { page: 2 }), key(1, "to-b", Action::Page { page: 1 })], dials: vec![] },
            Page { name: "B".into(), keys: vec![key(0, "to-a", Action::Page { page: 0 })], dials: vec![] },
            Page { name: "C".into(), keys: vec![], dials: vec![] },
        ];
        p
    }

    #[test]
    fn remove_page_fixes_links() {
        let mut p = three_pages();
        assert!(p.remove_page(1)); // remove B
        assert_eq!(p.pages.len(), 2);
        assert_eq!(p.pages[0].keys[0].action, Action::Page { page: 1 }); // C shifted down
        assert_eq!(p.pages[0].keys[1].action, Action::None); // pointed at B
        assert!(p.validate().is_ok());
        assert!(!Profile { pages: vec![p.pages[0].clone()], ..p.clone() }.clone().remove_page(0)); // never remove the last
    }

    #[test]
    fn move_page_keeps_links_on_same_page() {
        let mut p = three_pages();
        assert!(p.move_page(0, 2)); // order: B, C, A
        let names: Vec<_> = p.pages.iter().map(|x| x.name.as_str()).collect();
        assert_eq!(names, ["B", "C", "A"]);
        // B's key linked to A, which is now index 2
        assert_eq!(p.pages[0].keys[0].action, Action::Page { page: 2 });
        // A (now last) linked to C (index 1) and B (index 0)
        assert_eq!(p.pages[2].keys[0].action, Action::Page { page: 1 });
        assert_eq!(p.pages[2].keys[1].action, Action::Page { page: 0 });
        assert!(p.validate().is_ok());
        assert!(!p.move_page(1, 1));
    }

    #[test]
    fn page_edits_fix_dial_links() {
        let mut p = three_pages();
        let dial = serde_json::json!({"index": 0, "right": {"type": "page", "page": 2}, "left": {"type": "page", "page": 1}});
        p.pages[0].dials.push(serde_json::from_value(dial).unwrap());
        assert!(p.remove_page(1));
        assert_eq!(p.pages[0].dials[0].right, Action::Page { page: 1 });
        assert_eq!(p.pages[0].dials[0].left, Action::None);
        assert!(p.validate().is_ok());
        p.pages[0].dials[0].press = Action::Page { page: 9 };
        assert!(p.validate().is_err());
    }

    #[test]
    fn presets_are_valid() {
        for preset in PRESETS {
            let mut p = Profile::default();
            p.apply_preset(preset);
            assert!(p.validate().is_ok(), "{}", preset.name);
        }
    }

    #[test]
    fn set_and_remove_key() {
        let mut p = three_pages();
        p.set_key(2, key(5, "x", Action::None));
        p.set_key(2, key(5, "y", Action::None));
        assert_eq!(p.pages[2].keys.len(), 1);
        assert_eq!(p.pages[2].keys[0].label, "y");
        p.remove_key(2, 5);
        assert!(p.pages[2].keys.is_empty());
    }

    #[test]
    fn search_finds_labels_actions_and_pages() {
        let mut p = three_pages();
        p.set_key(2, key(3, "녹화 시작", Action::Hotkey { keys: "ctrl+r".into() }));
        p.set_key(2, key(4, "Docs", Action::OpenUrl { url: "https://example.com/Guide".into() }));
        assert_eq!(p.search("녹화").len(), 1);
        assert_eq!(p.search("GUIDE")[0].key, Some(4)); // action text, case-insensitive
        assert_eq!(p.search("ctrl+r")[0].page, 2);
        let by_page = p.search("b");
        assert!(by_page.iter().any(|h| h.key.is_none() && h.title == "B"));
        assert!(p.search("   ").is_empty());
        assert!(p.search("zzz").is_empty());
    }

    #[test]
    fn colors() {
        assert_eq!(parse_hex_color("#1e5ac8"), Some([30, 90, 200]));
        assert_eq!(parse_hex_color("1E5AC8"), Some([30, 90, 200]));
        assert_eq!(parse_hex_color("#12"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
        assert_eq!(hex_color([30, 90, 200]), "#1e5ac8");
    }

    #[test]
    fn strip_slots() {
        let mut p = Profile::default();
        assert_eq!(p.slots(), 15);
        p.strip = 3;
        assert_eq!(p.slots(), 18);
        p.strip = 9;
        assert!(p.validate().is_err());
    }
}
