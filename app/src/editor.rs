//! Native profile editor laid out like the Stream Deck app: key canvas in the middle, action list
//! on the right (drag an action onto a key), settings for the selected key below the canvas.
//! Changes are saved automatically.
use crate::text_input::TextInput;
use gpui::{prelude::*, *};
use opendeck_core::edit::{describe, hex_color, parse_hex_color};
use opendeck_core::host::context;
use opendeck_core::plugins::{Cmd, Launch};
use opendeck_core::profile::{Action, KeyCfg, Profile};
use opendeck_core::{render, Host};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

// Dark theme close to the Stream Deck app.
const HEADER: u32 = 0x161616;
const CANVAS: u32 = 0x1e1e1e;
const PANEL: u32 = 0x262626;
const SIDEBAR: u32 = 0x232323;
const HOVER: u32 = 0x2f2f2f;
const LINE: u32 = 0x333333;
const FG: u32 = 0xececec;
const MUTED: u32 = 0x8e8e8e;
const ACCENT: u32 = 0x3d7bf7;
const KEY_EMPTY: u32 = 0x121212;
const DANGER: u32 = 0xe5534b;
const WARN: u32 = 0xd9a32a;
const KEY: f32 = 92.0;
const FACE_PX: u32 = 144;

const PALETTE: [u32; 10] = [0x000000, 0x20242f, 0x1e5ac8, 0xc84632, 0x28963c, 0x5a3ca0, 0xc89614, 0x0e8c8c, 0xb43c78, 0x6e6e78];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    None,
    Url,
    App,
    Hotkey,
    /// A one-key Hotkey for a media key (index into MEDIA_KEYS).
    Media(usize),
    PageInd,
    Clock,
    Date,
    Profile,
    Run,
    Page,
    Next,
    Prev,
    Plugin,
}

/// Built-in actions as (kind, name, glyph, category).
const BUILTINS: [(Kind, &str, &str, &str); 17] = [
    (Kind::Url, "Website", "↗", "System"),
    (Kind::App, "Open App", "◰", "System"),
    (Kind::Hotkey, "Hotkey", "⌘", "System"),
    (Kind::Run, "Run Command", "›_", "System"),
    (Kind::Media(0), "Play / Pause", "⏯", "Media"),
    (Kind::Media(1), "Next Track", "⏭", "Media"),
    (Kind::Media(2), "Previous Track", "⏮", "Media"),
    (Kind::Media(3), "Volume Up", "+", "Media"),
    (Kind::Media(4), "Volume Down", "−", "Media"),
    (Kind::Media(5), "Mute", "×", "Media"),
    (Kind::Page, "Go to Page", "#", "Navigation"),
    (Kind::Next, "Next Page", "→", "Navigation"),
    (Kind::Prev, "Previous Page", "←", "Navigation"),
    (Kind::PageInd, "Page Indicator", "⋯", "Navigation"),
    (Kind::Profile, "Switch Profile", "⇄", "Navigation"),
    (Kind::Clock, "Clock", "◷", "Display"),
    (Kind::Date, "Date", "▦", "Display"),
];

/// Hotkey names of the media actions (see `hotkey::parse`).
const MEDIA_KEYS: [&str; 6] = ["playpause", "nexttrack", "prevtrack", "volumeup", "volumedown", "mute"];

impl Kind {
    fn of(a: &Action) -> Kind {
        match a {
            Action::None => Kind::None,
            Action::OpenUrl { .. } => Kind::Url,
            Action::Hotkey { keys } => MEDIA_KEYS.iter().position(|m| m.eq_ignore_ascii_case(keys.trim())).map_or(Kind::Hotkey, Kind::Media),
            Action::OpenApp { .. } => Kind::App,
            Action::PageIndicator => Kind::PageInd,
            Action::Clock => Kind::Clock,
            Action::SwitchProfile { .. } => Kind::Profile,
            Action::Date => Kind::Date,
            Action::Run { .. } => Kind::Run,
            Action::Page { .. } => Kind::Page,
            Action::NextPage => Kind::Next,
            Action::PrevPage => Kind::Prev,
            Action::Plugin { .. } => Kind::Plugin,
        }
    }

    fn has_text(self) -> bool {
        matches!(self, Kind::Url | Kind::App | Kind::Hotkey | Kind::Run)
    }

    fn build(self, text: &str, page: usize) -> Action {
        match self {
            Kind::Url => Action::OpenUrl { url: text.into() },
            Kind::Hotkey => Action::Hotkey { keys: text.into() },
            Kind::App => Action::OpenApp { app: text.into() },
            Kind::Media(i) => Action::Hotkey { keys: MEDIA_KEYS[i].into() },
            Kind::PageInd => Action::PageIndicator,
            Kind::Clock => Action::Clock,
            Kind::Profile => Action::SwitchProfile { profile: text.into() },
            Kind::Date => Action::Date,
            Kind::Run => Action::Run { command: text.into() },
            Kind::Page => Action::Page { page },
            Kind::Next => Action::NextPage,
            Kind::Prev => Action::PrevPage,
            Kind::None | Kind::Plugin => Action::None,
        }
    }

    fn builtin(self) -> Option<(&'static str, &'static str)> {
        BUILTINS.iter().find(|b| b.0 == self).map(|b| (b.1, b.2))
    }
}

fn action_text(a: &Action) -> String {
    match a {
        Action::OpenUrl { url } => url.clone(),
        Action::Hotkey { keys } => keys.clone(),
        Action::Run { command } => command.clone(),
        Action::OpenApp { app } => app.clone(),
        _ => String::new(),
    }
}

/// An action being dragged from the action list.
#[derive(Clone)]
struct DragAction {
    kind: Kind,
    plugin_action: Option<String>,
    name: SharedString,
}

impl Render for DragAction {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drag_tile(self.name.clone())
    }
}

/// A key being dragged to another position.
#[derive(Clone)]
struct DragKey {
    index: usize,
    name: SharedString,
}

impl Render for DragKey {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        drag_tile(self.name.clone())
    }
}

fn drag_tile(name: SharedString) -> impl IntoElement {
    div()
        .size(px(KEY * 0.8))
        .rounded(px(12.))
        .bg(rgb(0x2a2a2a))
        .border_2()
        .border_color(rgb(ACCENT))
        .opacity(0.9)
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .text_color(rgb(FG))
        .child(name)
}

fn button(id: impl Into<ElementId>, text: impl Into<SharedString>, primary: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(if primary { ACCENT } else { 0x323232 }))
        .text_sm()
        .text_color(rgb(FG))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(text.into())
}

fn caption(t: &str) -> Div {
    div().text_xs().text_color(rgb(MUTED)).child(t.to_string())
}

/// Square glyph badge used as the icon of built-in actions.
fn glyph(g: &str, size: f32) -> Div {
    div()
        .size(px(size))
        .flex_none()
        .rounded_md()
        .bg(rgb(0x3a3a3a))
        .flex()
        .items_center()
        .justify_center()
        .text_sm()
        .text_color(rgb(FG))
        .child(g.to_string())
}

fn icon_or_glyph(icon: Option<ImageSource>, g: &str, size: f32) -> AnyElement {
    match icon {
        Some(p) => img(p).size(px(size)).flex_none().rounded_md().into_any_element(),
        None => glyph(g, size).into_any_element(),
    }
}

pub struct Editor {
    host: Arc<Host>,
    /// Deck being edited: "" = default profile (remote deck), else a hardware deck's name.
    dev: String,
    /// The user picked a deck; until then follow the first one that connects.
    dev_chosen: bool,
    /// Index of the profile being edited (follows the deck's active profile).
    prof: usize,
    profile_name: Entity<TextInput>,
    profile_apps: Entity<TextInput>,
    /// Profile last known to be live on the host; `draft` is the working copy, saved automatically.
    base: Profile,
    draft: Profile,
    page: usize,
    sel: Option<usize>,
    status: Option<(String, bool)>,
    seen: u64,
    host_page: usize,
    remote: String,
    /// http://127.0.0.1:port of the local web server (property inspectors), if it runs.
    web: Option<String>,
    plugins_dir: PathBuf,
    search: Entity<TextInput>,
    filter: Entity<TextInput>,
    page_name: Entity<TextInput>,
    page_apps: Entity<TextInput>,
    label: Entity<TextInput>,
    icon: Entity<TextInput>,
    value: Entity<TextInput>,
    hex: Entity<TextInput>,
    collapsed: HashSet<String>,
    faces: HashMap<usize, (String, Arc<Image>)>,
    /// Recording a shortcut for the selected Hotkey key: the next key press is captured here.
    recording: bool,
    /// Right-click menu: key position and where it opened.
    menu: Option<(usize, Point<Pixels>)>,
    /// Key copied with the right-click menu.
    clip: Option<KeyCfg>,
    rec_focus: FocusHandle,
    /// Newer release found on GitHub; `updating` while it downloads.
    update: Option<crate::update::Release>,
    updating: bool,
    /// Built-in action glyphs for the action list and inspector.
    glyphs: HashMap<String, Option<Arc<Image>>>,
    // autosave bookkeeping
    prev_draft: Profile,
    last_edit: Instant,
    last_try: Option<Profile>,
    _subs: Vec<Subscription>,
}

impl Editor {
    pub fn new(host: Arc<Host>, remote: String, web: Option<String>, plugins_dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let mk = |cx: &mut Context<Self>, ph: &str| cx.new(|cx| TextInput::new(cx, ph));
        let search = mk(cx, "Search keys and pages…");
        let filter = mk(cx, "Search actions");
        let page_name = mk(cx, "Page name");
        let page_apps = mk(cx, "Show this page while these apps are in front: Safari, code.exe");
        let profile_name = mk(cx, "Profile name");
        let profile_apps = mk(cx, "Switch to this profile for apps: Safari, com.microsoft.VSCode, code.exe");
        let label = mk(cx, "Title (\\n = new line)");
        let icon = mk(cx, "Custom image path (optional)");
        let value = mk(cx, "");
        let hex = mk(cx, "#rrggbb");
        let subs = vec![
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.observe(&filter, |_, _, cx| cx.notify()),
            cx.observe(&page_name, |this, _, cx| this.on_page_name(cx)),
            cx.observe(&page_apps, |this, _, cx| this.on_page_apps(cx)),
            cx.observe(&profile_name, |this, _, cx| this.on_profile_name(cx)),
            cx.observe(&profile_apps, |this, _, cx| this.on_profile_apps(cx)),
            cx.observe(&label, |this, _, cx| this.on_label(cx)),
            cx.observe(&icon, |this, _, cx| this.on_icon(cx)),
            cx.observe(&value, |this, _, cx| this.on_value(cx)),
            cx.observe(&hex, |this, _, cx| this.on_hex(cx)),
        ];
        // Start on the first connected deck, if any.
        let dev = host.devices().into_iter().next().unwrap_or_default();
        let prof = host.profiles(&dev).1;
        let draft = host.profile(&dev);
        let host_page = host.page(&dev);
        let mut ed = Editor {
            host,
            dev,
            dev_chosen: false,
            prof,
            profile_name,
            profile_apps,
            base: draft.clone(),
            prev_draft: draft.clone(),
            draft,
            page: host_page,
            sel: None,
            status: None,
            seen: 0,
            host_page,
            remote,
            web,
            plugins_dir,
            search,
            filter,
            page_name,
            page_apps,
            label,
            icon,
            value,
            hex,
            collapsed: HashSet::new(),
            faces: HashMap::new(),
            glyphs: HashMap::new(),
            last_edit: Instant::now(),
            last_try: None,
            _subs: subs,
            recording: false,
            menu: None,
            clip: None,
            rec_focus: cx.focus_handle(),
            update: None,
            updating: false,
        };
        ed.sync_inputs(cx);

        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            if this.update(cx, |ed, cx| ed.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let rel = cx.background_executor().spawn(async { crate::update::check() }).await;
            let _ = this.update(cx, |ed, cx| {
                ed.update = rel;
                cx.notify();
            });
        })
        .detach();
        ed
    }

    fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(rel) = self.update.clone() else { return };
        if self.updating {
            return;
        }
        self.updating = true;
        self.status = Some((format!("Downloading OpenDeck OS {}…", rel.version), false));
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let res = cx.background_executor().spawn(async move { crate::update::install(&rel) }).await;
            let _ = this.update(cx, |ed, cx| match res {
                Ok(()) => cx.quit(),
                Err(e) => {
                    ed.updating = false;
                    ed.status = Some((format!("Update failed: {e}"), true));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Periodic: autosave quiet edits, follow changes made elsewhere (device, plugins, web editor).
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.draft != self.prev_draft {
            self.prev_draft = self.draft.clone();
            self.last_edit = Instant::now();
        }
        if self.draft != self.base && self.last_edit.elapsed() > Duration::from_millis(400) && self.last_try.as_ref() != Some(&self.draft) {
            self.save(cx);
        }
        let now = self.host.version.load(Ordering::SeqCst);
        if now == self.seen {
            return;
        }
        self.seen = now;
        if !self.dev_chosen && self.dev.is_empty() {
            if let Some(d) = self.host.devices().into_iter().next() {
                self.select_dev(d, cx);
            }
        }
        if self.host.profiles(&self.dev).1 != self.prof {
            // The deck switched profile (app focus, a key, another editor): follow it.
            if self.draft != self.base {
                self.save(cx);
            }
            self.reload(cx);
        }
        let live = self.host.profile_at(&self.dev, self.prof).unwrap_or_else(|| self.host.profile(&self.dev));
        if live != self.base {
            if self.draft == self.base {
                self.draft = live.clone();
                self.prev_draft = live.clone();
                self.page = self.page.min(self.draft.pages.len().saturating_sub(1));
                self.sync_inputs(cx);
            }
            self.base = live;
        }
        let hp = self.host.page(&self.dev);
        if hp != self.host_page {
            self.host_page = hp;
            if hp != self.page && hp < self.draft.pages.len() {
                self.page = hp;
                self.sel = None;
                self.sync_inputs(cx);
            }
        }
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        // Plugin settings are changed by the plugin / its property inspector, not here. If a slot still holds
        // what was last saved there, take the live settings (they may have changed meanwhile). A slot whose
        // key was moved or replaced keeps the settings that travelled with it.
        let live = self.host.profile_at(&self.dev, self.prof).unwrap_or_else(|| self.host.profile(&self.dev));
        let plugin_at = |p: &Profile, pi: usize, i: usize| match p.key(pi, i).map(|k| &k.action) {
            Some(Action::Plugin { uuid, settings }) => Some((uuid.clone(), settings.clone())),
            _ => None,
        };
        for (pi, pg) in self.draft.pages.iter_mut().enumerate() {
            for k in pg.keys.iter_mut() {
                if let Action::Plugin { uuid, settings } = &mut k.action {
                    let unchanged = plugin_at(&self.base, pi, k.index) == Some((uuid.clone(), settings.clone()));
                    if let Some((lu, ls)) = plugin_at(&live, pi, k.index).filter(|_| unchanged) {
                        if lu == *uuid {
                            *settings = ls;
                        }
                    }
                }
            }
        }
        self.prev_draft = self.draft.clone();
        self.last_try = Some(self.draft.clone());
        match self.host.set_profile_at(&self.dev, self.prof, self.draft.clone()) {
            Ok(()) => {
                self.base = self.draft.clone();
                self.status = None;
                if self.host.page(&self.dev) != self.page {
                    self.host.set_page(&self.dev, self.page);
                }
            }
            Err(e) => self.status = Some((e, true)),
        }
        cx.notify();
    }

    // ---- state helpers -------------------------------------------------------------------

    fn key_mut(&mut self) -> Option<&mut KeyCfg> {
        let sel = self.sel?;
        self.draft.pages.get_mut(self.page)?.keys.iter_mut().find(|k| k.index == sel)
    }

    fn selected(&self) -> Option<&KeyCfg> {
        self.draft.key(self.page, self.sel?)
    }

    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let name = self.draft.pages.get(self.page).map(|p| p.name.clone()).unwrap_or_default();
        self.page_name.update(cx, |i, cx| i.set_text(&name, cx));
        let apps = self.draft.pages.get(self.page).map(|p| p.apps.join(", ")).unwrap_or_default();
        self.page_apps.update(cx, |i, cx| i.set_text(&apps, cx));
        let (pn, pa) = (self.draft.name.clone(), self.draft.apps.join(", "));
        self.profile_name.update(cx, |i, cx| i.set_text(&pn, cx));
        self.profile_apps.update(cx, |i, cx| i.set_text(&pa, cx));
        let (label, icon, value, hex) = match self.selected() {
            Some(k) => (k.label.replace('\n', "\\n"), k.icon.clone().unwrap_or_default(), action_text(&k.action), hex_color(k.color)),
            None => Default::default(),
        };
        self.label.update(cx, |i, cx| i.set_text(&label, cx));
        self.icon.update(cx, |i, cx| i.set_text(&icon, cx));
        self.value.update(cx, |i, cx| i.set_text(&value, cx));
        self.hex.update(cx, |i, cx| i.set_text(&hex, cx));
    }

    fn select_page(&mut self, p: usize, cx: &mut Context<Self>) {
        self.page = p.min(self.draft.pages.len().saturating_sub(1));
        self.sel = None;
        // Like the Stream Deck app: the device follows the page shown in the editor.
        self.host.set_page(&self.dev, self.page);
        self.sync_inputs(cx);
        cx.notify();
    }

    fn select_key(&mut self, page: usize, key: Option<usize>, cx: &mut Context<Self>) {
        if page != self.page {
            self.select_page(page, cx);
        }
        self.sel = key;
        self.recording = false;
        self.sync_inputs(cx);
        cx.notify();
    }

    // ---- input observers (write-through to the draft; no-ops when unchanged) ---------------

    fn on_page_name(&mut self, cx: &mut Context<Self>) {
        let t = self.page_name.read(cx).text().to_string();
        if let Some(p) = self.draft.pages.get_mut(self.page) {
            if !t.is_empty() && p.name != t {
                p.name = t;
                cx.notify();
            }
        }
    }

    fn on_page_apps(&mut self, cx: &mut Context<Self>) {
        let apps: Vec<String> = self.page_apps.read(cx).text().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if let Some(p) = self.draft.pages.get_mut(self.page) {
            if p.apps != apps {
                p.apps = apps;
                cx.notify();
            }
        }
    }

    fn on_profile_name(&mut self, cx: &mut Context<Self>) {
        let t = self.profile_name.read(cx).text().trim().to_string();
        if !t.is_empty() && self.draft.name != t {
            self.draft.name = t;
            cx.notify();
        }
    }

    fn on_profile_apps(&mut self, cx: &mut Context<Self>) {
        let apps: Vec<String> = self.profile_apps.read(cx).text().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        if self.draft.apps != apps {
            self.draft.apps = apps;
            cx.notify();
        }
    }

    /// Show and edit another profile of this deck.
    fn select_profile(&mut self, i: usize, cx: &mut Context<Self>) {
        if self.draft != self.base {
            self.save(cx);
        }
        self.host.select_profile(&self.dev, i);
        self.reload(cx);
    }

    fn add_profile(&mut self, cx: &mut Context<Self>) {
        if self.draft != self.base {
            self.save(cx);
        }
        let n = self.host.profiles(&self.dev).0.len() + 1;
        if self.host.add_profile(&self.dev, &format!("Profile {n}")).is_some() {
            self.reload(cx);
        }
    }

    fn delete_profile(&mut self, cx: &mut Context<Self>) {
        if self.host.remove_profile(&self.dev, self.prof) {
            self.reload(cx);
        }
    }

    /// Profiles of the deck: pick, add, rename, bind to apps, delete. Pages live inside a profile.
    fn profile_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = div().flex().items_center().gap_2().px_4().py_2().flex_none().bg(rgb(PANEL)).border_b_1().border_color(rgb(LINE)).text_sm();
        if self.dev.is_empty() {
            return bar.child(div().text_color(rgb(MUTED)).child("Remote deck (iPhone/iPad): one profile"));
        }
        let (names, active) = self.host.profiles(&self.dev);
        let mut bar = bar.child(div().text_color(rgb(MUTED)).child("PROFILE"));
        for (i, n) in names.into_iter().enumerate() {
            bar = bar.child(button(("prof", i), n, i == active).on_click(cx.listener(move |this, _, _, cx| this.select_profile(i, cx))));
        }
        bar.child(button("add-prof", "+ Profile", false).on_click(cx.listener(|this, _, _, cx| this.add_profile(cx))))
            .child(div().w(px(12.)))
            .child(div().w(px(150.)).child(self.profile_name.clone()))
            .child(div().flex_1().min_w_0().child(self.profile_apps.clone()))
            .child(button("del-prof", "Delete profile", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_profile(cx))))
    }

    fn on_label(&mut self, cx: &mut Context<Self>) {
        let t = self.label.read(cx).text().replace("\\n", "\n");
        if let Some(k) = self.key_mut() {
            if k.label != t {
                k.label = t;
                cx.notify();
            }
        }
    }

    fn on_icon(&mut self, cx: &mut Context<Self>) {
        let t = self.icon.read(cx).text().trim().to_string();
        let v = if t.is_empty() { None } else { Some(t) };
        if let Some(k) = self.key_mut() {
            if k.icon != v {
                k.icon = v;
                cx.notify();
            }
        }
    }

    fn on_value(&mut self, cx: &mut Context<Self>) {
        let t = self.value.read(cx).text().to_string();
        if let Some(k) = self.key_mut() {
            let kind = Kind::of(&k.action);
            if kind.has_text() && action_text(&k.action) != t {
                k.action = kind.build(&t, 0);
                cx.notify();
            }
        }
    }

    fn on_hex(&mut self, cx: &mut Context<Self>) {
        let Some(c) = parse_hex_color(self.hex.read(cx).text()) else { return };
        if let Some(k) = self.key_mut() {
            if k.color != c {
                k.color = c;
                cx.notify();
            }
        }
    }

    // ---- commands --------------------------------------------------------------------------

    /// Put an action on a key (drop from the action list, or click with a key selected).
    fn assign(&mut self, index: usize, d: &DragAction, cx: &mut Context<Self>) {
        let old = self.draft.key(self.page, index).cloned();
        let target = (self.page + 1) % self.draft.pages.len().max(1);
        let key = match &d.plugin_action {
            Some(uuid) => KeyCfg {
                index,
                label: String::new(),
                color: [0, 0, 0],
                icon: None,
                action: Action::Plugin { uuid: uuid.clone(), settings: serde_json::json!({}) },
            },
            None => KeyCfg {
                index,
                // These draw their own picture (favicon, app icon, glyph, page number).
                label: if matches!(d.kind, Kind::Url | Kind::App | Kind::Media(_) | Kind::PageInd | Kind::Clock | Kind::Date) { String::new() } else { d.name.to_string() },
                color: old.as_ref().map(|k| k.color).filter(|c| *c != [0, 0, 0]).unwrap_or([32, 36, 48]),
                icon: None,
                action: d.kind.build("", target),
            },
        };
        self.draft.set_key(self.page, key);
        self.sel = Some(index);
        self.sync_inputs(cx);
        cx.notify();
    }

    /// Swap two key positions (drag a key onto another).
    fn move_key(&mut self, from: usize, to: usize, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        if let Some(pg) = self.draft.pages.get_mut(self.page) {
            for k in pg.keys.iter_mut() {
                if k.index == from {
                    k.index = to;
                } else if k.index == to {
                    k.index = from;
                }
            }
        }
        self.sel = Some(to);
        self.sync_inputs(cx);
        cx.notify();
    }

    fn delete_key(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.sel {
            self.draft.remove_key(self.page, i);
            self.sync_inputs(cx);
            cx.notify();
        }
    }

    /// Right-click menu commands.
    fn menu_cmd(&mut self, cmd: &str, cx: &mut Context<Self>) {
        let Some((i, _)) = self.menu.take() else { return };
        let key = self.draft.key(self.page, i).cloned();
        if matches!(cmd, "copy" | "cut") {
            self.clip = key;
        }
        match cmd {
            "cut" | "delete" => self.draft.remove_key(self.page, i),
            "paste" => {
                if let Some(mut k) = self.clip.clone() {
                    k.index = i;
                    self.draft.set_key(self.page, k);
                }
            }
            _ => {}
        }
        self.sel = Some(i);
        self.sync_inputs(cx);
        cx.notify();
    }

    fn context_menu(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (i, pos) = self.menu?;
        let has = self.draft.key(self.page, i).is_some();
        let item = |id: &'static str, text: &'static str, on: bool, danger: bool, cx: &mut Context<Self>| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_sm()
                .text_sm()
                .text_color(rgb(if !on { MUTED } else if danger { DANGER } else { FG }))
                .when(on, |d| d.cursor_pointer().hover(|s| s.bg(rgb(ACCENT)).text_color(rgb(FG))).on_click(cx.listener(move |this, _, _, cx| this.menu_cmd(id, cx))))
                .child(text)
        };
        Some(deferred(
            anchored().position(pos).snap_to_window().child(
                div()
                    .id("menu")
                    .occlude()
                    .min_w(px(160.))
                    .p_1()
                    .flex()
                    .flex_col()
                    .bg(rgb(PANEL))
                    .border_1()
                    .border_color(rgb(LINE))
                    .rounded_md()
                    .shadow_lg()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }))
                    .child(item("copy", "Copy", has, false, cx))
                    .child(item("cut", "Cut", has, false, cx))
                    .child(item("paste", "Paste", self.clip.is_some(), false, cx))
                    .child(div().my_1().h(px(1.)).bg(rgb(LINE)))
                    .child(item("delete", "Delete", has, true, cx)),
            ),
        )
        .with_priority(1))
    }

    fn set_color(&mut self, c: [u8; 3], cx: &mut Context<Self>) {
        if let Some(k) = self.key_mut() {
            k.color = c;
        }
        self.hex.update(cx, |i, cx| i.set_text(&hex_color(c), cx));
        cx.notify();
    }

    fn set_target_page(&mut self, p: usize, cx: &mut Context<Self>) {
        if let Some(k) = self.key_mut() {
            k.action = Action::Page { page: p };
        }
        cx.notify();
    }

    fn add_page(&mut self, cx: &mut Context<Self>) {
        let name = format!("Page {}", self.draft.pages.len() + 1);
        let n = self.draft.add_page(&name);
        self.select_page(n, cx);
    }

    fn delete_page(&mut self, cx: &mut Context<Self>) {
        if self.draft.remove_page(self.page) {
            let p = self.page.min(self.draft.pages.len() - 1);
            self.select_page(p, cx);
        } else {
            self.status = Some(("At least one page is required".into(), true));
            cx.notify();
        }
    }

    fn move_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let to = self.page as isize + delta;
        if to >= 0 && self.draft.move_page(self.page, to as usize) {
            self.page = to as usize;
            cx.notify();
        }
    }

    fn change_strip(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.draft.strip = (self.draft.strip as isize + delta).clamp(0, 16) as usize;
        if self.sel.is_some_and(|s| s >= self.draft.slots()) {
            self.sel = None;
            self.sync_inputs(cx);
        }
        cx.notify();
    }

    fn install_plugin(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("Install".into()),
        });
        let dir = self.plugins_dir.clone();
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(src) = paths.into_iter().next() else { return };
            let res = opendeck_core::plugins::install(&src, &dir);
            let _ = this.update(cx, |ed, cx| {
                ed.status = Some(match res {
                    Ok(p) => {
                        ed.host.send_plugin(Cmd::Rescan);
                        (format!("Installed {}", p.file_name().unwrap_or_default().to_string_lossy()), false)
                    }
                    Err(e) => (format!("Install failed: {e:#}"), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn open_inspector(&mut self, cx: &mut Context<Self>) {
        let (Some(web), Some(sel)) = (&self.web, self.sel) else { return };
        let ctx = context(&self.dev, self.page, sel).replace('%', "%25").replace(' ', "%20").replace('|', "%7C").replace('&', "%26").replace('#', "%23");
        let url = format!("{web}/pi?context={ctx}&token={}", self.host.token);
        cx.open_url(&url);
    }

    // ---- rendering -------------------------------------------------------------------------

    /// The key face exactly as the device draws it (cached until the key or host state changes).
    fn face(&mut self, i: usize) -> Option<Arc<Image>> {
        let cfg = self.draft.key(self.page, i)?;
        let ctx = context(&self.dev, self.page, i);
        let sig = format!("{}|{}|{}", ctx, self.host.version.load(Ordering::SeqCst), serde_json::to_string(cfg).unwrap_or_default());
        if let Some((s, img)) = self.faces.get(&i) {
            if *s == sig {
                return Some(img.clone());
            }
        }
        let png = render::encode_png(&self.host.render_cfg(Some(cfg), &ctx, FACE_PX));
        let img = Arc::new(Image::from_bytes(ImageFormat::Png, png));
        self.faces.insert(i, (sig, img.clone()));
        Some(img)
    }

    /// A key press while recording: becomes the selected key's shortcut.
    fn record_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        let m = &k.modifiers;
        if k.key == "escape" && !(m.control || m.alt || m.shift || m.platform) {
            self.recording = false;
        } else {
            match opendeck_core::hotkey::record(m.control, m.alt, m.shift, m.platform, &k.key) {
                Ok(text) => {
                    self.recording = false;
                    self.status = None;
                    self.value.update(cx, |t, cx| t.set_text(&text, cx));
                }
                // A bare modifier: keep waiting for the key.
                Err(_) if k.key.is_empty() => {}
                Err(e) => self.status = Some((e, true)),
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The glyph a built-in action draws on its key, on a list-icon background.
    fn glyph_img(&mut self, kind: Kind) -> Option<ImageSource> {
        let a = kind.build("", 0);
        let body = opendeck_core::icons::builtin(&a)?;
        self.glyphs
            .entry(format!("{:?}{body}", opendeck_core::icons::tile(&a)))
            .or_insert_with(|| {
                let pic = opendeck_core::icons::action_image(&a, false, true)?;
                let png = render::encode_png(&render::compose([58, 58, 58], Some(&pic), "", None, 56));
                Some(Arc::new(Image::from_bytes(ImageFormat::Png, png)))
            })
            .clone()
            .map(Into::into)
    }

    fn key_cell(&mut self, i: usize, cx: &mut Context<Self>) -> Stateful<Div> {
        self.cell(i, KEY, 14., "", cx)
    }

    /// A key position: `size` px, corner `radius`, `hint` shown while empty.
    fn cell(&mut self, i: usize, size: f32, radius: f32, hint: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let selected = self.sel == Some(i);
        let page = self.page;
        let face = self.face(i);
        let name: SharedString = self.draft.key(page, i).map(|k| if k.label.is_empty() { format!("Key {}", i + 1) } else { k.label.replace('\n', " ") }).unwrap_or_default().into();
        let mut d = div()
            .id(("cell", i))
            .size(px(size))
            .flex_none()
            .rounded(px(radius))
            .overflow_hidden()
            .bg(rgb(KEY_EMPTY))
            .border_2()
            .border_color(if selected { rgb(ACCENT) } else { rgb(0x2a2a2a) })
            .cursor_pointer()
            .when(!selected, |d| d.hover(|s| s.border_color(rgb(0x555555))))
            .drag_over::<DragAction>(|s, _, _, _| s.border_color(rgb(ACCENT)).bg(rgb(0x1c2740)))
            .drag_over::<DragKey>(|s, _, _, _| s.border_color(rgb(ACCENT)))
            .on_drop(cx.listener(move |this, d: &DragAction, _, cx| this.assign(i, d, cx)))
            .on_drop(cx.listener(move |this, d: &DragKey, _, cx| this.move_key(d.index, i, cx)))
            .on_click(cx.listener(move |this, _, _, cx| this.select_key(page, Some(i), cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.select_key(page, Some(i), cx);
                this.menu = Some((i, e.position));
                cx.notify();
            }));
        if let Some(face) = face {
            d = d
                .on_drag(DragKey { index: i, name }, |d: &DragKey, _, _, cx| cx.new(|_| d.clone()))
                .child(img(face).size_full());
        } else if !hint.is_empty() {
            d = d.flex().items_center().justify_center().text_color(rgb(MUTED)).child(hint);
        }
        d
    }

    /// A dial as on the device: turn left, press (the knob), turn right.
    fn knob(&mut self, base: usize, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(self.cell(base, 44., 22., "↺", cx))
            .child(self.cell(base + 1, KEY, KEY / 2., "●", cx).border_4())
            .child(self.cell(base + 2, 44., 22., "↻", cx))
    }

    /// Dials of the deck being edited, and the first strip index they use.
    fn dials(&self) -> (usize, usize) {
        let n = self.host.layout(&self.dev).map_or(0, |l| l.dials);
        let strip = self.draft.strip;
        if n * 3 > strip {
            return (0, 0);
        }
        (n, self.draft.cols * self.draft.rows + strip - n * 3)
    }

    /// Edit another deck's profile (saving pending edits to the current one first).
    fn select_dev(&mut self, dev: String, cx: &mut Context<Self>) {
        if dev == self.dev {
            return;
        }
        if self.draft != self.base {
            self.save(cx);
        }
        self.dev = dev;
        self.reload(cx);
    }

    /// Load the deck's active profile into the editor.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.prof = self.host.profiles(&self.dev).1;
        let live = self.host.profile(&self.dev);
        self.base = live.clone();
        self.prev_draft = live.clone();
        self.draft = live;
        self.last_try = None;
        self.host_page = self.host.page(&self.dev);
        self.page = self.host_page.min(self.draft.pages.len().saturating_sub(1));
        self.sel = None;
        self.status = None;
        self.faces.clear();
        self.sync_inputs(cx);
        cx.notify();
    }

    fn header(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let connected = self.host.devices();
        let mut tabs = div().flex().items_center().gap_1();
        for (n, dev) in self.host.decks().into_iter().enumerate() {
            let on = dev.is_empty() || connected.contains(&dev);
            let name = if dev.is_empty() { "Remote deck".to_string() } else { dev.clone() };
            let sel = dev == self.dev;
            tabs = tabs.child(
                div()
                    .id(("dev", n))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if sel { 0x2d3b55 } else { 0x262626 }))
                    .border_1()
                    .border_color(rgb(if sel { ACCENT } else { 0x262626 }))
                    .hover(|s| s.bg(rgb(0x333333)))
                    .child(div().size(px(8.)).rounded_full().bg(rgb(if on { 0x4cc38a } else { 0x555555 })))
                    .child(div().text_sm().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dev_chosen = true;
                        this.select_dev(dev.clone(), cx)
                    })),
            );
        }
        let saving = if let Some((msg, err)) = self.status.clone() {
            div().text_sm().text_color(rgb(if err { DANGER } else { 0x4cc38a })).child(msg)
        } else if self.draft != self.base {
            div().text_sm().text_color(rgb(MUTED)).child("Saving…")
        } else {
            div().text_sm().text_color(rgb(MUTED)).child("All changes saved")
        };
        div()
            .flex()
            .items_center()
            .gap_4()
            .px_4()
            .h(px(52.))
            .flex_none()
            .bg(rgb(HEADER))
            .border_b_1()
            .border_color(rgb(LINE))
            .child(tabs)
            .child(div().flex_1())
            .child(saving)
            .children(self.update.as_ref().filter(|_| !self.updating).map(|r| {
                button("update", format!("Update to {}", r.version), true).on_click(cx.listener(|this, _, _, cx| this.install_update(cx)))
            }))
            .child(div().w(px(260.)).child(self.search.clone()))
    }

    fn canvas(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).text().to_string();
        let base = div().id("canvas").flex_1().min_h_0().bg(rgb(CANVAS)).overflow_y_scroll();
        if !query.trim().is_empty() {
            return base.p_5().child(self.search_results(&query, cx)).into_any_element();
        }
        let (cols, rows, strip) = (self.draft.cols, self.draft.rows, self.draft.strip);
        let grid_keys = cols * rows;
        let mut grid = div().flex().flex_col().gap(px(14.));
        for r in 0..rows {
            let mut row = div().flex().gap(px(14.));
            for c in 0..cols {
                row = row.child(self.key_cell(r * cols + c, cx));
            }
            grid = grid.child(row);
        }
        let (dials, dial0) = self.dials();
        let plain = if dials > 0 { dial0 - grid_keys } else { strip };
        let mut deck = div().flex().items_center().p(px(22.)).rounded(px(26.)).bg(rgb(0x0b0b0b)).border_1().border_color(rgb(0x2c2c2c)).child(grid);
        if plain > 0 {
            let mut col = div().flex().flex_col().gap(px(14.)).ml(px(22.)).pl(px(22.)).border_l_1().border_color(rgb(0x2c2c2c));
            for n in 0..plain {
                col = col.child(self.key_cell(grid_keys + n, cx));
            }
            deck = deck.child(col);
        }
        // One dial sits beside the keys (AU05); several sit in a row under them (AKP05/N4).
        if dials == 1 {
            deck = deck.child(div().ml(px(22.)).child(self.knob(dial0, cx)));
        } else if dials > 1 {
            let mut row = div().flex().gap(px(22.)).justify_center();
            for d in 0..dials {
                row = row.child(self.knob(dial0 + d * 3, cx));
            }
            deck = div().flex().flex_col().items_center().gap(px(18.)).p(px(22.)).rounded(px(26.)).bg(rgb(0x0b0b0b)).border_1().border_color(rgb(0x2c2c2c)).child(deck.p_0().border_0()).child(row);
        }
        // my_auto rather than justify_center: centred when it fits, scrollable (not clipped) when not.
        base.flex()
            .flex_col()
            .items_center()
            .p_6()
            .child(div().my_auto().flex().flex_col().items_center().gap_5().child(deck).child(self.page_bar(cx)))
            .into_any_element()
    }

    fn page_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.draft.pages.len();
        let page = self.page;
        let mut dots = div().flex().items_center().gap_2();
        for i in 0..n {
            dots = dots.child(
                div()
                    .id(("dot", i))
                    .size(px(if i == page { 10. } else { 8. }))
                    .rounded_full()
                    .bg(rgb(if i == page { FG } else { 0x555555 }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.select_page(i, cx))),
            );
        }
        let strip = self.draft.strip;
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(button("prev", "‹", false).on_click(cx.listener(move |this, _, _, cx| this.select_page((page + n - 1) % n, cx))))
                    .child(dots)
                    .child(button("next", "›", false).on_click(cx.listener(move |this, _, _, cx| this.select_page((page + 1) % n, cx))))
                    .child(button("add-page", "+ Page", false).on_click(cx.listener(|this, _, _, cx| this.add_page(cx)))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(div().w(px(180.)).child(self.page_name.clone()))
                    .child(button("pg-left", "◀ Move", false).on_click(cx.listener(|this, _, _, cx| this.move_page(-1, cx))))
                    .child(button("pg-right", "Move ▶", false).on_click(cx.listener(|this, _, _, cx| this.move_page(1, cx))))
                    .child(button("del-page", "Delete page", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_page(cx))))
                    .child(div().w(px(12.)))
                    .child(format!("Side keys: {strip}"))
                    .child(button("strip-", "−", false).on_click(cx.listener(|this, _, _, cx| this.change_strip(-1, cx))))
                    .child(button("strip+", "+", false).on_click(cx.listener(|this, _, _, cx| this.change_strip(1, cx)))),
            )
            .child(div().w(px(520.)).text_sm().child(self.page_apps.clone()))
    }

    fn search_results(&mut self, query: &str, cx: &mut Context<Self>) -> impl IntoElement {
        let hits = self.draft.search(query);
        let mut col = div().flex().flex_col().gap_2().w_full().max_w(px(640.));
        col = col.child(caption(&format!("{} result(s)", hits.len())));
        for (n, h) in hits.into_iter().enumerate() {
            let (page, key) = (h.page, h.key);
            col = col.child(
                div()
                    .id(("hit", n))
                    .p_3()
                    .rounded_md()
                    .bg(rgb(PANEL))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.search.update(cx, |i, cx| i.set_text("", cx));
                        window.blur();
                        match key {
                            Some(k) => this.select_key(page, Some(k), cx),
                            None => this.select_page(page, cx),
                        }
                    }))
                    .child(div().text_sm().child(h.title))
                    .child(caption(&h.detail)),
            );
        }
        col
    }

    fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let matches = |cat: &str, name: &str| q.is_empty() || name.to_lowercase().contains(&q) || cat.to_lowercase().contains(&q);
        let cat = self.host.catalog();

        // (category, icon, warning, rows); a row is (action, icon, fallback glyph, tooltip)
        type Row = (DragAction, Option<ImageSource>, &'static str, String);
        type Group = (String, Option<PathBuf>, Option<String>, Vec<Row>);
        let mut groups: Vec<Group> = vec![];
        for group in ["System", "Media", "Navigation", "Display"] {
            let rows: Vec<Row> = BUILTINS
                .iter()
                .filter(|b| b.3 == group && matches(group, b.1))
                .map(|b| (DragAction { kind: b.0, plugin_action: None, name: b.1.into() }, self.glyph_img(b.0), b.2, String::new()))
                .collect();
            groups.push((group.to_string(), None, None, rows));
        }
        for p in &cat.plugins {
            let warn = match &p.launch {
                Launch::Unsupported(why) => Some(why.clone()),
                _ => None,
            };
            let rows = p
                .actions
                .iter()
                .filter(|a| matches(&p.category, &a.name))
                .map(|a| (DragAction { kind: Kind::Plugin, plugin_action: Some(a.uuid.clone()), name: a.name.clone().into() }, a.icon.clone().map(Into::into), "•", a.tooltip.clone()))
                .collect();
            groups.push((p.category.clone(), p.icon.clone(), warn, rows));
        }

        let mut list = div().id("actions").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().pb_3();
        for (gi, (name, icon, warn, rows)) in groups.into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            let open = !self.collapsed.contains(&name) || !q.is_empty();
            let key = name.clone();
            list = list.child(
                div()
                    .id(("cat", gi))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(HOVER)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&key) {
                            this.collapsed.insert(key.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().w(px(12.)).text_xs().text_color(rgb(MUTED)).child(if open { "▾" } else { "▸" }))
                    .when_some(icon, |d, p| d.child(img(p).size(px(18.)).flex_none()))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).child(name)),
            );
            if let Some(w) = warn {
                list = list.child(div().px_3().pl(px(34.)).pb_1().text_xs().text_color(rgb(WARN)).child(w));
            }
            if !open {
                continue;
            }
            for (ri, (drag, icon, g, tip)) in rows.into_iter().enumerate() {
                let click = drag.clone();
                list = list.child(
                    div()
                        .id(("act", gi * 1000 + ri))
                        .flex()
                        .items_center()
                        .gap_3()
                        .pl(px(30.))
                        .pr_3()
                        .py(px(6.))
                        .cursor_grab()
                        .hover(|s| s.bg(rgb(HOVER)))
                        .on_drag(drag.clone(), |d: &DragAction, _, _, cx| cx.new(|_| d.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(i) = this.sel {
                                this.assign(i, &click, cx);
                            }
                        }))
                        .child(icon_or_glyph(icon, g, 28.))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(div().text_sm().child(drag.name.clone()))
                                .when(!tip.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(tip))),
                        ),
                );
            }
        }
        for (dir, err) in &cat.errors {
            list = list.child(div().px_3().py_1().text_xs().text_color(rgb(DANGER)).child(format!("{}: {err}", dir.file_name().unwrap_or_default().to_string_lossy())));
        }

        let dir = self.plugins_dir.clone();
        div()
            .w(px(300.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(rgb(SIDEBAR))
            .border_l_1()
            .border_color(rgb(LINE))
            .child(div().p_3().child(self.filter.clone()))
            .child(list)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(button("install", "Install plugin…", true).on_click(cx.listener(|this, _, _, cx| this.install_plugin(cx))))
                    .child(button("plugins-dir", "Folder", false).on_click(move |_, _, _| {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = open::that(&dir);
                    })),
            )
    }

    fn inspector(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = div()
            .id("inspector")
            .h(px(290.))
            .flex_none()
            .bg(rgb(PANEL))
            .border_t_1()
            .border_color(rgb(LINE))
            .p_4()
            .overflow_y_scroll();
        let Some(sel) = self.sel else {
            return panel.child(caption("Select a key, or drag an action from the list on the right onto a key.")).into_any_element();
        };
        let grid_keys = self.draft.cols * self.draft.rows;
        let (dials, dial0) = self.dials();
        let where_ = if dials > 0 && sel >= dial0 && sel < dial0 + dials * 3 {
            let d = (sel - dial0) / 3;
            let part = ["turn left", "press", "turn right"][(sel - dial0) % 3];
            if dials == 1 { format!("Knob · {part}") } else { format!("Dial {} · {part}", d + 1) }
        } else if sel >= grid_keys {
            format!("Side key {}", sel - grid_keys + 1)
        } else {
            format!("Key {}", sel + 1)
        };
        let Some(key) = self.selected().cloned() else {
            return panel.child(div().text_sm().child(where_)).child(caption("Empty — drag an action here, or click one in the list.")).into_any_element();
        };

        let cat = self.host.catalog();
        let kind = Kind::of(&key.action);
        let (title, subtitle, icon, glyph_txt, plugin_def) = match &key.action {
            Action::Plugin { uuid, .. } => match cat.action(uuid) {
                Some((p, a)) => (a.name.clone(), p.name.clone(), a.icon.clone().map(Into::into), "•", Some(a.clone())),
                None => (uuid.clone(), "Plugin not installed".to_string(), None, "?", None),
            },
            a => {
                let (n, g) = Kind::of(a).builtin().unwrap_or(("No action", "·"));
                (n.to_string(), "OpenDeck OS".to_string(), self.glyph_img(Kind::of(a)), g, None)
            }
        };

        // Left: what the key looks like.
        let mut sw = div().flex().flex_wrap().gap_1();
        for (n, c) in PALETTE.iter().enumerate() {
            let col = [(c >> 16) as u8, (c >> 8) as u8, *c as u8];
            sw = sw.child(
                div()
                    .id(("sw", n))
                    .size(px(20.))
                    .rounded_md()
                    .bg(rgb(*c))
                    .border_2()
                    .border_color(if key.color == col { rgb(0xffffff) } else { rgb(0x444444) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_color(col, cx))),
            );
        }
        let left = div()
            .w(px(360.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .child(caption("TITLE"))
            .child(self.label.clone())
            .child(caption("BACKGROUND"))
            .child(div().flex().gap_2().items_center().child(sw).child(div().w(px(96.)).child(self.hex.clone())))
            .child(caption("IMAGE"))
            .child(self.icon.clone());

        // Right: what the key does.
        let mut right = div().flex_1().min_w_0().flex().flex_col().gap_2();
        if kind.has_text() {
            let hint = match kind {
                Kind::Url => "URL (https://… or mailto:…)",
                Kind::Hotkey => "Keys, e.g. cmd+shift+4, ctrl+c, f5, playpause, volumeup",
                Kind::App => "App name or path, e.g. Safari, /Applications/Slack.app, notepad.exe",
                _ => "Command (runs on this computer)",
            };
            right = right.child(caption(hint));
            if kind == Kind::Hotkey {
                let rec = if self.recording {
                    div()
                        .id("rec-box")
                        .track_focus(&self.rec_focus)
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(0x5a1f1f))
                        .border_1()
                        .border_color(rgb(DANGER))
                        .text_sm()
                        .child("● Press the shortcut… (Esc cancels)")
                        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.record_key(&ev.keystroke, cx)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.recording = false;
                            cx.notify();
                        }))
                } else {
                    button("rec", "● Record", false).on_click(cx.listener(|this, _, window, cx| {
                        this.recording = true;
                        window.focus(&this.rec_focus);
                        cx.notify();
                    }))
                };
                right = right.child(div().flex().gap_2().items_center().child(div().flex_1().child(self.value.clone())).child(rec));
            } else {
                right = right.child(self.value.clone());
            }
        }
        if let Action::Page { page: target } = key.action {
            let mut pg = div().flex().flex_wrap().gap_2();
            for (i, p) in self.draft.pages.iter().enumerate() {
                pg = pg.child(button(("target", i), p.name.clone(), i == target).on_click(cx.listener(move |this, _, _, cx| this.set_target_page(i, cx))));
            }
            right = right.child(caption("GO TO")).child(pg);
        }
        if let Action::SwitchProfile { profile } = &key.action {
            let mut pg = div().flex().flex_wrap().gap_2();
            for (i, n) in self.host.profiles(&self.dev).0.into_iter().enumerate() {
                let on = n.eq_ignore_ascii_case(profile);
                let name = n.clone();
                pg = pg.child(button(("tprof", i), n, on).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(k) = this.key_mut() {
                        k.action = Action::SwitchProfile { profile: name.clone() };
                    }
                    cx.notify();
                })));
            }
            right = right.child(caption("SWITCH TO")).child(pg);
        }
        if let Action::Plugin { settings, .. } = &key.action {
            match &plugin_def {
                Some(a) => {
                    if !a.tooltip.is_empty() {
                        right = right.child(div().text_sm().text_color(rgb(MUTED)).child(a.tooltip.clone()));
                    }
                    if a.pi.is_some() && self.web.is_some() {
                        right = right.child(
                            div().flex().child(button("pi", "Open action settings ↗", true).on_click(cx.listener(|this, _, _, cx| this.open_inspector(cx)))),
                        );
                    } else if a.pi.is_none() {
                        right = right.child(caption("This action has no settings."));
                    }
                    let mut s = serde_json::to_string(settings).unwrap_or_default();
                    if s.len() > 300 {
                        s = format!("{}…", s.chars().take(300).collect::<String>());
                    }
                    right = right.child(caption("SETTINGS")).child(div().text_xs().text_color(rgb(MUTED)).font_family("monospace").child(s));
                }
                None => right = right.child(div().text_sm().text_color(rgb(WARN)).child("Install the plugin that provides this action to use it.")),
            }
        } else {
            right = right.child(caption(&describe(&key.action, &self.draft.pages)));
        }

        panel
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(icon_or_glyph(icon, glyph_txt, 32.))
                    .child(div().flex().flex_col().child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(title)).child(caption(&format!("{subtitle} · {where_}"))))
                    .child(div().flex_1())
                    .child(button("del-key", "Delete", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_key(cx)))),
            )
            .child(div().flex().gap_6().child(left).child(right))
            .into_any_element()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Clicking elsewhere ends recording.
        if self.recording && !self.rec_focus.is_focused(window) && window.focused(cx).is_some() {
            self.recording = false;
        }
        div()
            .size_full()
            .bg(rgb(CANVAS))
            .text_color(rgb(FG))
            .flex()
            .flex_col()
            .child(self.header(cx))
            .child(self.profile_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(div().flex_1().min_w_0().flex().flex_col().child(self.canvas(cx)).child(self.inspector(cx)))
                    .child(self.sidebar(cx)),
            )
            .child(div().px_4().py_1().flex_none().bg(rgb(HEADER)).border_t_1().border_color(rgb(LINE)).text_xs().text_color(rgb(MUTED)).child(self.remote.clone()))
            .children(self.context_menu(cx))
    }
}
