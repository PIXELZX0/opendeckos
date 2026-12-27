//! Native profile editor laid out like Logi Options+: a home screen with every deck, and a deck
//! screen with sections on the left, the deck in the middle and the selected key plus the action
//! library on the right (drag an action onto a key, or click one). Changes are saved automatically.
use crate::perms::Perm;
use crate::text_input::TextInput;
use gpui::{prelude::*, *};
use opendeck_core::device::elgato::{has_touch_points, has_touch_strip};
use opendeck_core::edit::{describe, hex_color, parse_hex_color};
use opendeck_core::host::{context, LogoWrite};
use opendeck_core::hotkey::{Mod, Modifier, Side};
use opendeck_core::market::{self, Downloads, Product};
use opendeck_core::plugins::{Cmd, Launch};
use opendeck_core::profile::{Action, BRIGHTNESS_STEP, DEFAULT_COLOR, DialControl, DiscordControl, KeyCfg, Profile};
use opendeck_core::{discord, render, Host};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

// Flat dark theme with a teal accent, close to Logi Options+.
const BG: u32 = 0x1a1a1a;
const PANEL: u32 = 0x222222;
const RAISED: u32 = 0x2b2b2b;
const HOVER: u32 = 0x2d2d2d;
const LINE: u32 = 0x303030;
const FG: u32 = 0xf2f2f2;
const MUTED: u32 = 0x8a8a8a;
const ACCENT: u32 = 0x4fe3c1;
const ON_ACCENT: u32 = 0x0d0d0d;
const CHIP: u32 = 0x0c0c0c;
const OK: u32 = 0x4cc38a;
const SCREEN_FRAME: u32 = 0x3a4154;
/// How much a deck picture grows under the pointer.
const GROW: f32 = 1.18;
const KEY_EMPTY: u32 = 0x121212;
const DANGER: u32 = 0xe5534b;
const WARN: u32 = 0xd9a32a;
const KEY: f32 = 84.0;
const FACE_PX: u32 = 144;

const PALETTE: [u32; 10] = [0x000000, 0x20242f, 0x1e5ac8, 0xc84632, 0x28963c, 0x5a3ca0, 0xc89614, 0x0e8c8c, 0xb43c78, 0x6e6e78];

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Home,
    Settings,
    /// Elgato Marketplace plugins.
    Market,
    Device,
    /// macOS privacy permissions still to grant.
    Permissions,
}

/// What a picked app goes into.
#[derive(Clone, Copy, PartialEq)]
enum AppTarget {
    /// The selected key's Open App action.
    Action,
    /// Apps that show the current page.
    Page,
    /// Apps that switch to the shown profile.
    Profile,
}

/// Sections of the deck screen (left menu).
#[derive(Clone, Copy, PartialEq)]
enum Nav {
    Keys,
    Pages,
    Profile,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    None,
    Url,
    App,
    Hotkey,
    /// A one-key Hotkey for a media key (index into MEDIA_KEYS).
    Media(usize),
    Discord(DiscordControl),
    PageInd,
    /// Deck brightness up (true) or down.
    Brightness(bool),
    /// A whole dial with its part of the LCD strip.
    Dial(DialControl),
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
const BUILTINS: [(Kind, &str, &str, &str); 30] = [
    (Kind::Dial(DialControl::Volume), "Volume", "◉", DIAL_GROUP),
    (Kind::Dial(DialControl::ScreenBrightness), "Screen", "◉", DIAL_GROUP),
    (Kind::Dial(DialControl::DeckBrightness), "Deck", "◉", DIAL_GROUP),
    (Kind::Dial(DialControl::Media), "Media", "◉", DIAL_GROUP),
    (Kind::Dial(DialControl::Pages), "Pages", "◉", DIAL_GROUP),
    (Kind::Dial(DialControl::Keys), "Shortcuts", "◉", DIAL_GROUP),
    (Kind::Url, "Website", "↗", "System"),
    (Kind::App, "Open App", "◰", "System"),
    (Kind::Hotkey, "Hotkey", "⌘", "System"),
    (Kind::Run, "Run Command", "›_", "System"),
    (Kind::Media(0), "Play / Pause", "⏯", "Media"),
    (Kind::Media(1), "Next Track", "⏭", "Media"),
    (Kind::Media(2), "Previous Track", "⏮", "Media"),
    (Kind::Media(3), "Volume Up", "+", "Sound & Screen"),
    (Kind::Media(4), "Volume Down", "−", "Sound & Screen"),
    (Kind::Media(5), "Mute", "×", "Sound & Screen"),
    (Kind::Media(6), "Screen Brighter", "☀", "Sound & Screen"),
    (Kind::Media(7), "Screen Dimmer", "☼", "Sound & Screen"),
    (Kind::Discord(DiscordControl::Mute), "Toggle Mute", "🎙", "Discord"),
    (Kind::Discord(DiscordControl::Deafen), "Toggle Deafen", "🎧", "Discord"),
    (Kind::Discord(DiscordControl::PushToTalk), "Push to Talk", "🗣", "Discord"),
    (Kind::Page, "Go to Page", "#", "Navigation"),
    (Kind::Next, "Next Page", "→", "Navigation"),
    (Kind::Prev, "Previous Page", "←", "Navigation"),
    (Kind::PageInd, "Page Indicator", "⋯", "Navigation"),
    (Kind::Profile, "Switch Profile", "⇄", "Navigation"),
    (Kind::Brightness(true), "Deck Brighter", "☀", "Display"),
    (Kind::Brightness(false), "Deck Dimmer", "☼", "Display"),
    (Kind::Clock, "Clock", "◷", "Display"),
    (Kind::Date, "Date", "▦", "Display"),
];

/// Actions for a whole dial; listed only for decks that have dials.
const DIAL_GROUP: &str = "Dial + LCD";

/// Categories of the built-in actions, in list order.
const BUILTIN_GROUPS: [&str; 7] = [DIAL_GROUP, "System", "Media", "Sound & Screen", "Discord", "Navigation", "Display"];

/// Hotkey names of the media actions (see `hotkey::parse`).
const MEDIA_KEYS: [&str; 8] = ["playpause", "nexttrack", "prevtrack", "volumeup", "volumedown", "mute", "brightnessup", "brightnessdown"];

impl Kind {
    fn of(a: &Action) -> Kind {
        match a {
            Action::None => Kind::None,
            Action::OpenUrl { .. } => Kind::Url,
            Action::Hotkey { keys } => MEDIA_KEYS.iter().position(|m| m.eq_ignore_ascii_case(keys.trim())).map_or(Kind::Hotkey, Kind::Media),
            Action::OpenApp { .. } => Kind::App,
            Action::Discord { control, .. } => Kind::Discord(*control),
            Action::PageIndicator => Kind::PageInd,
            Action::Brightness { delta } => Kind::Brightness(*delta >= 0),
            Action::Dial { control, .. } => Kind::Dial(*control),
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
        matches!(self, Kind::Url | Kind::App | Kind::Hotkey | Kind::Discord(_) | Kind::Run)
    }

    fn build(self, text: &str, page: usize) -> Action {
        match self {
            Kind::Url => Action::OpenUrl { url: text.into() },
            Kind::Hotkey => Action::Hotkey { keys: text.into() },
            Kind::App => Action::OpenApp { app: text.into() },
            Kind::Media(i) => Action::Hotkey { keys: MEDIA_KEYS[i].into() },
            Kind::Discord(control) => Action::Discord { control, keys: text.into() },
            Kind::PageInd => Action::PageIndicator,
            Kind::Brightness(up) => Action::Brightness { delta: if up { BRIGHTNESS_STEP } else { -BRIGHTNESS_STEP } },
            Kind::Dial(control) => Action::Dial { control, keys: Default::default() },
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

/// The text the value field edits; `part` picks one of a dial's three shortcuts.
fn action_text(a: &Action, part: usize) -> String {
    match a {
        Action::Dial { keys, .. } => keys[part].clone(),
        Action::OpenUrl { url } => url.clone(),
        Action::Hotkey { keys } | Action::Discord { keys, .. } => keys.clone(),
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
        .bg(rgb(if primary { ACCENT } else { RAISED }))
        .text_sm()
        .text_color(rgb(if primary { ON_ACCENT } else { FG }))
        .when(primary, |d| d.font_weight(FontWeight::SEMIBOLD))
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(text.into())
}

/// Round icon button (back, +, ‹ ›).
fn icon_btn(id: impl Into<ElementId>, g: &'static str) -> Stateful<Div> {
    div().id(id).size(px(28.)).flex_none().flex().items_center().justify_center().rounded_full().cursor_pointer().text_color(rgb(FG)).hover(|s| s.bg(rgb(HOVER))).child(g)
}

fn title(t: impl Into<SharedString>) -> Div {
    div().text_3xl().font_weight(FontWeight::BOLD).child(t.into())
}

/// Small section label inside panels.
fn section(t: &str) -> Div {
    div().pt_2().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(rgb(MUTED)).child(t.to_uppercase())
}

/// Black chip with a status dot, like the battery chip of Logi Options+.
fn status_chip(on: bool, text: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py(px(6.))
        .rounded_md()
        .bg(rgb(CHIP))
        .border_1()
        .border_color(rgb(LINE))
        .text_sm()
        .child(div().size(px(8.)).rounded_full().bg(rgb(if on { OK } else { 0x555555 })))
        .child(text.into())
}

/// Small picture of a deck for the home screen: key colours of the page it shows.
fn mini_deck(p: &Profile, page: usize, dials: usize, screen: bool, scale: f32) -> Div {
    let sz = |v: f32| px(v * scale);
    let cell = |k: Option<&KeyCfg>| {
        let c = match k {
            Some(k) if k.color != [0, 0, 0] => u32::from_be_bytes([0, k.color[0], k.color[1], k.color[2]]),
            Some(_) => 0x303030,
            None => KEY_EMPTY,
        };
        div().size(sz(26.)).rounded(sz(6.)).bg(rgb(c)).border_1().border_color(rgb(0x2a2a2a))
    };
    let mut grid = div().flex().flex_col().gap(sz(6.));
    for r in 0..p.rows {
        let mut row = div().flex().gap(sz(6.));
        for c in 0..p.cols {
            row = row.child(cell(p.key(page, r * p.cols + c)));
        }
        grid = grid.child(row);
    }
    // Same places as on the canvas: an upright deck (one column, AU05) has its dial on top, a single
    // dial sits beside the keys, several sit in a row under them (below the touch strip, if any).
    let upright = p.cols == 1 && p.rows > 1;
    let dials = if dials * 3 <= p.strip { dials } else { 0 };
    let under = dials > 1 && !upright;
    let slot = (p.cols as f32 * 32. / dials.max(1) as f32).max(if under { 32. } else { 26. });
    let mut knobs = div().flex();
    for _ in 0..dials {
        knobs = knobs.child(div().when(under, |d| d.w(sz(slot))).flex().justify_center().child(div().size(sz(26.)).rounded_full().bg(rgb(0x202020)).border_2().border_color(rgb(0x3a3a3a))));
    }
    // ponytail: shows at most one column of side keys.
    let plain = p.strip - dials * 3;
    let mut side = div().flex().flex_col().gap(sz(6.)).pl(sz(10.)).border_l_1().border_color(rgb(0x262626));
    for n in 0..plain.min(p.rows.max(1)) {
        side = side.child(cell(p.key(page, p.cols * p.rows + n)));
    }
    let deck = div().flex().when(upright || under, |d| d.flex_col().items_center()).gap(sz(10.)).p(sz(14.)).rounded(sz(16.)).bg(rgb(0x0b0b0b)).border_1().border_color(rgb(0x262626)).shadow_lg();
    if upright {
        return deck.when(dials > 0, |d| d.child(knobs)).child(grid);
    }
    let keys = div().flex().gap(sz(10.)).child(grid).when(plain > 0, |d| d.child(side));
    let strip = div().w(sz(p.cols as f32 * 32. - 6.)).h(sz(15.)).rounded(sz(3.)).bg(rgb(0x000000)).border_1().border_color(rgb(SCREEN_FRAME));
    deck.child(keys).when(under && screen, |d| d.child(strip)).when(dials > 0, |d| d.child(knobs))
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
        Some(p) => img(p).size(px(size)).flex_none().rounded(px(size * 0.22)).into_any_element(),
        None => glyph(g, size).into_any_element(),
    }
}

/// The Marketplace screen.
struct Market {
    query: Entity<TextInput>,
    free_only: bool,
    products: Vec<Product>,
    /// Number of matches in all.
    total: usize,
    icons: HashMap<String, Arc<Image>>,
    error: Option<String>,
    loading: bool,
    /// Counts searches; answers to older ones are dropped.
    run: usize,
    /// Text of the last search.
    searched: Option<String>,
    /// Where the back arrow leads.
    back: Screen,
    /// Product whose page was opened, and the watch on the download folder.
    waiting: Option<(String, Downloads)>,
    polled: Instant,
    /// Downloaded plugin file the user has not answered about yet.
    found: Option<PathBuf>,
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
    /// Remote decks connected at the last tick.
    remotes: usize,
    /// Deck card under the pointer on the home screen.
    hovered: Option<String>,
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
    /// Modifiers pressed so far in this recording press; released with no other key, they are the shortcut.
    rec_mods: Vec<Mod>,
    /// Shortcut of a Shortcuts dial being edited: 0 turn left, 1 press, 2 turn right.
    dial_part: usize,
    /// Permissions not granted yet, checked about once a second.
    missing: Vec<Perm>,
    perms_checked: Instant,
    /// Right-click menu: key position and where it opened.
    menu: Option<(usize, Point<Pixels>)>,
    /// Profile menu: the profile right-clicked (None: the "+" menu), where it opened, running apps.
    prof_menu: Option<(Option<usize>, Point<Pixels>, Vec<String>)>,
    /// App picker: what it fills, where it opened, the apps to choose from.
    app_pick: Option<(AppTarget, Point<Pixels>, Vec<opendeck_core::focus::App>)>,
    app_filter: Entity<TextInput>,
    /// Custom Discord status text.
    discord_text: Entity<TextInput>,
    /// Key copied with the right-click menu.
    clip: Option<KeyCfg>,
    market: Market,
    rec_focus: FocusHandle,
    screen: Screen,
    nav: Nav,
    /// Newer release found on GitHub; `updating` while it downloads.
    update: Option<crate::update::Release>,
    updating: bool,
    /// A manual update check is running.
    checking: bool,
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
        let app_filter = mk(cx, "Search apps");
        let discord_text = mk(cx, "What Discord shows, e.g. Streaming");
        discord_text.update(cx, |t, cx| t.set_text(&discord::presence().text, cx));
        let query = mk(cx, "Search the Elgato Marketplace");
        let subs = vec![
            cx.observe(&query, |this, _, cx| this.on_market_query(cx)),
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
            cx.observe(&app_filter, |_, _, cx| cx.notify()),
            cx.observe(&discord_text, |_, t, cx| {
                discord::set_presence(discord::Presence { text: t.read(cx).text().to_string(), ..discord::presence() });
            }),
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
            remotes: 0,
            hovered: None,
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
            discord_text,
            _subs: subs,
            recording: false,
            rec_mods: vec![],
            dial_part: 0,
            missing: Perm::missing(),
            perms_checked: Instant::now(),
            menu: None,
            prof_menu: None,
            app_pick: None,
            app_filter,
            clip: None,
            market: Market {
                query,
                free_only: false,
                products: vec![],
                total: 0,
                icons: HashMap::new(),
                error: None,
                loading: false,
                run: 0,
                searched: None,
                back: Screen::Home,
                waiting: None,
                polled: Instant::now(),
                found: None,
            },
            rec_focus: cx.focus_handle(),
            screen: Screen::Home,
            nav: Nav::Keys,
            update: None,
            updating: false,
            checking: false,
        };
        ed.sync_inputs(cx);
        if !ed.missing.is_empty() {
            ed.screen = Screen::Permissions;
        }

        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            if this.update(cx, |ed, cx| ed.tick(cx)).is_err() {
                break;
            }
        })
        .detach();
        // Look for a new release now and every 6 hours; a failed check keeps an update already found.
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| loop {
            let rel = cx.background_executor().spawn(async { crate::update::check() }).await;
            let alive = this.update(cx, |ed, cx| {
                if rel.is_some() && !ed.updating {
                    ed.update = rel;
                    cx.notify();
                }
            });
            if alive.is_err() {
                break;
            }
            cx.background_executor().timer(Duration::from_secs(6 * 60 * 60)).await;
        })
        .detach();
        ed
    }

    /// "Check for updates": same check as the 6-hourly one, but says when there is nothing new.
    fn check_update(&mut self, cx: &mut Context<Self>) {
        if self.checking || self.updating {
            return;
        }
        self.checking = true;
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let rel = cx.background_executor().spawn(async { crate::update::check() }).await;
            let _ = this.update(cx, |ed, cx| {
                ed.checking = false;
                if rel.is_none() {
                    ed.status = Some((format!("OpenDeck OS {} is the latest version", crate::update::current()), false));
                }
                ed.update = rel.or(ed.update.take());
                cx.notify();
            });
        })
        .detach();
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
        if !self.missing.is_empty() && self.perms_checked.elapsed() > Duration::from_secs(1) {
            self.perms_checked = Instant::now();
            let missing = Perm::missing();
            if missing != self.missing {
                if missing.is_empty() && self.screen == Screen::Permissions {
                    self.screen = Screen::Home;
                }
                self.missing = missing;
                cx.notify();
            }
        }
        if self.market.polled.elapsed() > Duration::from_secs(1) {
            self.market.polled = Instant::now();
            if let Some(file) = self.market.waiting.as_mut().and_then(|(_, d)| d.poll()) {
                self.market.waiting = None;
                self.market.found = Some(file);
                cx.notify();
            }
        }
        if self.draft != self.prev_draft {
            self.prev_draft = self.draft.clone();
            self.last_edit = Instant::now();
        }
        if self.draft != self.base && self.last_edit.elapsed() > Duration::from_millis(400) && self.last_try.as_ref() != Some(&self.draft) {
            self.save(cx);
        }
        let remotes = self.host.remotes.load(Ordering::SeqCst);
        if remotes != self.remotes {
            self.remotes = remotes;
            if remotes == 0 && self.dev.is_empty() && self.screen == Screen::Device {
                if self.draft != self.base {
                    self.save(cx);
                }
                self.go_home(cx);
            }
            cx.notify();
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
            Some(k) => (k.label.replace('\n', "\\n"), k.icon.clone().unwrap_or_default(), action_text(&k.action, self.dial_part), hex_color(k.color)),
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
        self.dial_part = 0;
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

    /// New profile; with `app`, named after it and shown while it is in front.
    fn add_profile(&mut self, app: Option<String>, cx: &mut Context<Self>) {
        if self.draft != self.base {
            self.save(cx);
        }
        let name = app.clone().unwrap_or_else(|| format!("Profile {}", self.host.profiles(&self.dev).0.len() + 1));
        if self.host.add_profile(&self.dev, &name).is_some() {
            self.reload(cx);
            if let Some(app) = app {
                self.profile_apps.update(cx, |t, cx| t.set_text(&app, cx));
            }
        }
    }

    /// Bind the shown profile to `app`, or unbind it if bound.
    fn toggle_profile_app(&mut self, app: &str, cx: &mut Context<Self>) {
        let mut apps = self.draft.apps.clone();
        match apps.iter().position(|a| a.eq_ignore_ascii_case(app)) {
            Some(i) => {
                apps.remove(i);
            }
            None => apps.push(app.to_string()),
        }
        self.profile_apps.update(cx, |t, cx| t.set_text(&apps.join(", "), cx));
    }

    fn open_app_pick(&mut self, target: AppTarget, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut apps = opendeck_core::focus::apps();
        apps.retain(|a| if target == AppTarget::Action { a.open.is_some() } else { a.bind.is_some() });
        self.app_filter.update(cx, |t, cx| t.set_text("", cx));
        window.focus(&self.app_filter.focus_handle(cx));
        self.app_pick = Some((target, pos, apps));
        cx.notify();
    }

    /// Apps bound to the current page or the shown profile.
    fn bound_apps(&self, target: AppTarget) -> Vec<String> {
        match target {
            AppTarget::Page => self.draft.pages.get(self.page).map(|p| p.apps.clone()).unwrap_or_default(),
            AppTarget::Profile => self.draft.apps.clone(),
            AppTarget::Action => vec![],
        }
    }

    fn set_bound_apps(&mut self, target: AppTarget, apps: Vec<String>, cx: &mut Context<Self>) {
        let input = if target == AppTarget::Page { &self.page_apps } else { &self.profile_apps };
        input.update(cx, |t, cx| t.set_text(&apps.join(", "), cx));
    }

    fn pick_app(&mut self, target: AppTarget, app: &opendeck_core::focus::App, cx: &mut Context<Self>) {
        self.app_pick = None;
        match target {
            AppTarget::Action => {
                let v = app.open.clone().unwrap_or_default();
                self.value.update(cx, |t, cx| t.set_text(&v, cx));
            }
            _ => {
                let mut apps = self.bound_apps(target);
                let b = app.bind.clone().unwrap_or_default();
                if !apps.iter().any(|a| a.eq_ignore_ascii_case(&b)) {
                    apps.push(b);
                }
                self.set_bound_apps(target, apps, cx);
            }
        }
        cx.notify();
    }

    /// Bound apps as chips (✕ removes) and a button that opens the picker.
    fn app_chips(&self, target: AppTarget, cx: &mut Context<Self>) -> Div {
        let mut row = div().flex().flex_wrap().items_center().gap_2();
        for (n, a) in self.bound_apps(target).into_iter().enumerate() {
            row = row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl_3()
                    .pr_1()
                    .py(px(3.))
                    .rounded_md()
                    .bg(rgb(RAISED))
                    .text_sm()
                    .child(a.clone())
                    .child(icon_btn(("app-x", n), "✕").size(px(20.)).text_xs().on_click(cx.listener(move |this, _, _, cx| {
                        let mut apps = this.bound_apps(target);
                        apps.retain(|x| x != &a);
                        this.set_bound_apps(target, apps, cx);
                    }))),
            );
        }
        row.child(button("app-add", "+ Add app", false).on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, window, cx| this.open_app_pick(target, e.position, window, cx))))
    }

    /// Searchable list of apps; picking one fills the picker's target.
    fn app_picker(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (target, pos, apps) = self.app_pick.clone()?;
        let q = self.app_filter.read(cx).text().trim().to_lowercase();
        let mut list = div().id("app-list").max_h(px(360.)).overflow_y_scroll().flex().flex_col();
        let mut any = false;
        for (n, a) in apps.into_iter().filter(|a| a.name.to_lowercase().contains(&q)).enumerate() {
            any = true;
            list = list.child(
                div()
                    .id(("app-pick", n))
                    .px_3()
                    .py_1()
                    .rounded_sm()
                    .text_sm()
                    .truncate()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT)))
                    .child(a.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_app(target, &a, cx))),
            );
        }
        if !any {
            list = list.child(div().px_3().py_1().child(caption("No app found")));
        }
        Some(
            deferred(
                anchored().position(pos).snap_to_window().child(
                    div()
                        .id("app-picker")
                        .occlude()
                        .w(px(280.))
                        .p_1()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .bg(rgb(PANEL))
                        .border_1()
                        .border_color(rgb(LINE))
                        .rounded_md()
                        .shadow_lg()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.app_pick = None;
                            cx.notify();
                        }))
                        .child(self.app_filter.clone())
                        .child(list),
                ),
            )
            .with_priority(1),
        )
    }

    fn open_prof_menu(&mut self, prof: Option<usize>, pos: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(i) = prof {
            if i != self.prof {
                self.select_profile(i, cx);
            }
        }
        self.menu = None;
        self.prof_menu = Some((prof, pos, opendeck_core::focus::running()));
        cx.notify();
    }

    /// Right-click menu of a profile tab (apps it switches for, delete) or of "+" (new profile).
    fn profile_menu(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let (prof, pos, running) = self.prof_menu.clone()?;
        let item = |id: ElementId, text: String, on: bool, danger: bool| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_sm()
                .text_sm()
                .truncate()
                .text_color(rgb(if !on { MUTED } else if danger { DANGER } else { FG }))
                .when(on, |d| d.cursor_pointer().hover(|s| s.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT))))
                .child(text)
        };
        let label = |t: &str| div().px_3().pt_1().pb(px(2.)).text_xs().text_color(rgb(MUTED)).child(t.to_string());
        let line = || div().my_1().h(px(1.)).bg(rgb(LINE));
        let close = |this: &mut Self| this.prof_menu = None;
        let mut list = div().id("prof-apps").max_h(px(320.)).overflow_y_scroll().flex().flex_col();
        let mut menu = div()
            .id("prof-menu")
            .occlude()
            .w(px(240.))
            .p_1()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(LINE))
            .rounded_md()
            .shadow_lg()
            .on_mouse_down_out(cx.listener(move |this, _, _, cx| {
                close(this);
                cx.notify();
            }));
        match prof {
            None => {
                menu = menu
                    .child(item("prof-new".into(), "Empty profile".into(), true, false).on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.add_profile(None, cx);
                    })))
                    .child(line())
                    .child(label("Profile for an app"));
                for (n, app) in running.into_iter().enumerate() {
                    list = list.child(item(("prof-new-app", n).into(), app.clone(), true, false).on_click(cx.listener(move |this, _, _, cx| {
                        close(this);
                        this.add_profile(Some(app.clone()), cx);
                    })));
                }
            }
            Some(_) => {
                // Bound apps first (✓, click to remove), then running ones to add.
                let mut apps = self.draft.apps.clone();
                apps.extend(running.into_iter().filter(|r| !self.draft.apps.iter().any(|a| a.eq_ignore_ascii_case(r))));
                menu = menu.child(label("Switch to this profile for"));
                for (n, app) in apps.into_iter().enumerate() {
                    let on = self.draft.apps.iter().any(|a| a.eq_ignore_ascii_case(&app));
                    list = list.child(
                        item(("prof-app", n).into(), format!("{} {app}", if on { "✓" } else { "  " }), true, false)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_profile_app(&app, cx))),
                    );
                }
            }
        }
        menu = menu.child(list);
        if prof.is_some() {
            let can = self.host.profiles(&self.dev).0.len() > 1;
            menu = menu.child(line()).child(item("prof-del".into(), "Delete profile".into(), can, true).when(can, |d| {
                d.on_click(cx.listener(move |this, _, _, cx| {
                    close(this);
                    this.delete_profile(cx);
                }))
            }));
        }
        Some(deferred(anchored().position(pos).snap_to_window().child(menu)).with_priority(1))
    }

    fn delete_profile(&mut self, cx: &mut Context<Self>) {
        if self.host.remove_profile(&self.dev, self.prof) {
            self.reload(cx);
        }
    }

    /// Profiles of the deck: pick, add, rename, bind to apps, delete. Pages live inside a profile.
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
        let part = self.dial_part;
        if let Some(k) = self.key_mut() {
            if let Action::Dial { control: DialControl::Keys, keys } = &mut k.action {
                if keys[part] != t {
                    keys[part] = t;
                    cx.notify();
                }
                return;
            }
            let kind = Kind::of(&k.action);
            if kind.has_text() && action_text(&k.action, 0) != t {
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
        // A dial action goes on the dial, wherever on it it was dropped.
        let index = match (d.kind, self.dial_press(index)) {
            (Kind::Dial(_), None) => return self.dial_only(cx),
            (Kind::Dial(_), Some(press)) => press,
            _ => index,
        };
        self.dial_part = 0;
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
                label: if matches!(d.kind, Kind::Url | Kind::App | Kind::Media(_) | Kind::PageInd | Kind::Brightness(_) | Kind::Dial(_) | Kind::Clock | Kind::Date) { String::new() } else { d.name.to_string() },
                color: old.as_ref().map(|k| k.color).filter(|c| *c != [0, 0, 0]).unwrap_or(DEFAULT_COLOR),
                icon: None,
                action: d.kind.build(if let Kind::Discord(c) = d.kind { c.default_keys() } else { "" }, target),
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
        for (a, b) in [(from, to), (to, from)] {
            if self.is_dial(a) && self.dial_press(b) != Some(b) {
                return self.dial_only(cx);
            }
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
                    if matches!(k.action, Action::Dial { .. }) {
                        match self.dial_press(i) {
                            Some(press) => k.index = press,
                            None => return self.dial_only(cx),
                        }
                    }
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
                .when(on, |d| d.cursor_pointer().hover(|s| s.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT))).on_click(cx.listener(move |this, _, _, cx| this.menu_cmd(id, cx))))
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
        self.draft.strip = (self.draft.strip as isize + delta).clamp(0, opendeck_core::profile::MAX_STRIP as isize) as usize;
        if self.sel.is_some_and(|s| s >= self.draft.slots()) {
            self.sel = None;
            self.sync_inputs(cx);
        }
        cx.notify();
    }

    fn pick_wallpaper(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use as wallpaper".into()) });
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let ok = render::load_image(&path).is_some();
            let _ = this.update(cx, |ed, cx| {
                if ok {
                    ed.draft.background = Some(path.to_string_lossy().into_owned());
                    ed.status = None;
                } else {
                    ed.status = Some(("Not a picture OpenDeck OS can read (PNG, JPEG or SVG)".into(), true));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Save the whole wallpaper at the deck's screen size, for the vendor app's boot-logo setting.
    fn export_wallpaper(&mut self, cx: &mut Context<Self>) {
        if self.draft != self.base {
            self.save(cx);
        }
        let Some(img) = self.host.wallpaper_canvas(&self.dev, 85) else { return };
        let (w, h) = (img.width(), img.height());
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
        let rx = cx.prompt_for_new_path(&home.join("Downloads"), Some(&format!("deck-wallpaper-{w}x{h}.png")));
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let res = img.save(&path);
            let _ = this.update(cx, |ed, cx| {
                ed.status = Some(match res {
                    Ok(()) => {
                        cx.reveal_path(&path);
                        (format!("Saved {w}×{h} picture: set it as the boot logo in the StreamDock app"), false)
                    }
                    Err(e) => (format!("Saving failed: {e}"), true),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Nudge where key tiles are cut (`Profile::lcd_fit`). Saved at once, alone, so the deck shows
    /// the result live while other edits stay unsaved.
    fn nudge_fit(&mut self, i: usize, d: i32, cx: &mut Context<Self>) {
        let v = if d == 0 { [0; 5] } else { let mut v = self.draft.lcd_fit; v[i] += d; v };
        let mut base = self.base.clone();
        base.lcd_fit = v;
        match self.host.set_profile_at(&self.dev, self.prof, base.clone()) {
            Ok(()) => {
                self.base = base;
                self.draft.lcd_fit = v;
            }
            Err(e) => self.status = Some((e, true)),
        }
        cx.notify();
    }

    /// EXPERIMENTAL: write the wallpaper into the deck's boot logo after a warning.
    fn write_logo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft != self.base {
            self.save(cx);
        }
        let rx = window.prompt(
            PromptLevel::Warning,
            "Write the wallpaper into the deck? (experimental)",
            Some(
                "This replaces the deck's boot logo, the picture between the keys. It is stored in the deck's \
                 flash memory and stays after unplugging.\n\nThis uses an undocumented command. If it goes wrong \
                 the deck may show a broken picture or, in the worst case, stop starting up. Do not unplug the \
                 deck while it is writing (a few seconds). Do it only once per picture, not repeatedly.\n\n\
                 The safe way is the StreamDock app: use \"Export for StreamDock app\" instead.",
            ),
            &["Write to deck", "Cancel"],
            cx,
        );
        let (host, dev) = (self.host.clone(), self.dev.clone());
        cx.spawn(async move |_: WeakEntity<Editor>, _: &mut AsyncApp| {
            if rx.await == Ok(0) {
                host.request_logo(&dev);
            }
        })
        .detach();
    }

    fn install_plugin(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: true,
            multiple: false,
            prompt: Some("Install".into()),
        });
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(src) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |ed, cx| ed.install_from(src, cx));
        })
        .detach();
    }

    fn install_from(&mut self, src: PathBuf, cx: &mut Context<Self>) {
        let dir = self.plugins_dir.clone();
        self.status = Some(("Installing…".into(), false));
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let res = cx.background_executor().spawn(async move { opendeck_core::plugins::install(&src, &dir) }).await;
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

    fn open_market(&mut self, cx: &mut Context<Self>) {
        self.market.back = self.screen;
        self.screen = Screen::Market;
        self.status = None;
        if self.market.searched.is_none() || self.market.error.is_some() {
            self.search_market(false, cx);
        }
        cx.notify();
    }

    /// Search shortly after the last keystroke.
    fn on_market_query(&mut self, cx: &mut Context<Self>) {
        let text = self.market.query.read(cx).text().trim().to_string();
        if self.screen != Screen::Market || self.market.searched.as_ref() == Some(&text) {
            return;
        }
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |ed, cx| {
                let now = ed.market.query.read(cx).text().trim().to_string();
                if now == text && ed.market.searched.as_ref() != Some(&text) {
                    ed.search_market(false, cx);
                }
            });
        })
        .detach();
    }

    /// Start the search anew, or load the next results of the last one (`more`).
    fn search_market(&mut self, more: bool, cx: &mut Context<Self>) {
        let m = &mut self.market;
        if more && m.loading {
            return;
        }
        let query = match (&m.searched, more) {
            (Some(q), true) => q.clone(),
            _ => m.query.read(cx).text().trim().to_string(),
        };
        m.run += 1;
        m.loading = true;
        m.error = None;
        m.searched = Some(query.clone());
        if !more {
            m.products.clear();
            m.total = 0;
        }
        let (run, free, offset) = (m.run, m.free_only, m.products.len());
        cx.notify();
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| {
            let res = cx.background_executor().spawn(async move { market::search(&query, free, offset) }).await;
            let new = this.update(cx, |ed, cx| {
                let m = &mut ed.market;
                if m.run != run {
                    return vec![];
                }
                m.loading = false;
                cx.notify();
                match res {
                    Ok((mut p, total)) => {
                        m.total = total;
                        // The list may have shifted between two pages.
                        p.retain(|p| !m.products.iter().any(|o| o.id == p.id));
                        m.products.extend(p.iter().cloned());
                        p.retain(|p| !m.icons.contains_key(&p.id));
                        p
                    }
                    Err(e) => {
                        m.error = Some(format!("{e:#}"));
                        vec![]
                    }
                }
            });
            let Some(new) = new.ok().filter(|n| !n.is_empty()) else { return };
            let icons = cx.background_executor().spawn(async move { market::icons(&new) }).await;
            let _ = this.update(cx, |ed, cx| {
                ed.market.icons.extend(icons.into_iter().map(|(id, png)| (id, Arc::new(Image::from_bytes(ImageFormat::Png, png)))));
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
        let cfg = self.draft.key(self.page, i);
        // Empty keys show the wallpaper, if any.
        if cfg.is_none() && self.draft.background.is_none() {
            return None;
        }
        let ctx = context(&self.dev, self.page, i);
        let sig = format!("{}|{}|{}|{:?}", ctx, self.host.version.load(Ordering::SeqCst), serde_json::to_string(&cfg).unwrap_or_default(), self.draft.background);
        if let Some((s, img)) = self.faces.get(&i) {
            if *s == sig {
                return Some(img.clone());
            }
        }
        let png = render::encode_png(&self.host.render_cfg(cfg, &ctx, FACE_PX));
        let img = Arc::new(Image::from_bytes(ImageFormat::Png, png));
        self.faces.insert(i, (sig, img.clone()));
        Some(img)
    }

    /// A key press while recording: becomes the selected key's shortcut (Esc included).
    fn record_key(&mut self, k: &Keystroke, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if k.key.is_empty() {
            return;
        }
        let text = opendeck_core::hotkey::record(&held_mods(&k.modifiers), &k.key);
        self.finish_recording(text, cx);
    }

    /// Modifiers pressed and released with no other key in between become the shortcut ("ralt").
    fn record_mods(&mut self, m: &Modifiers, cx: &mut Context<Self>) {
        let held = held_mods(m);
        if held.is_empty() {
            let mods = std::mem::take(&mut self.rec_mods);
            if !mods.is_empty() {
                self.finish_recording(opendeck_core::hotkey::record(&mods, ""), cx);
            }
        } else {
            for h in held {
                if !self.rec_mods.contains(&h) {
                    self.rec_mods.push(h);
                }
            }
        }
    }

    fn finish_recording(&mut self, text: Result<String, String>, cx: &mut Context<Self>) {
        self.rec_mods.clear();
        match text {
            Ok(text) => {
                self.recording = false;
                self.status = None;
                self.value.update(cx, |t, cx| t.set_text(&text, cx));
            }
            Err(e) => self.status = Some((e, true)),
        }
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
                let png = render::encode_png(&render::compose([58, 58, 58], Some(&pic), "", None, 112));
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
            .drag_over::<DragAction>(|s, _, _, _| s.border_color(rgb(ACCENT)).bg(rgb(0x14302a)))
            .drag_over::<DragKey>(|s, _, _, _| s.border_color(rgb(ACCENT)))
            .on_drop(cx.listener(move |this, d: &DragAction, _, cx| this.assign(i, d, cx)))
            .on_drop(cx.listener(move |this, d: &DragKey, _, cx| this.move_key(d.index, i, cx)))
            .on_click(cx.listener(move |this, _, _, cx| this.select_key(page, Some(i), cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                this.select_key(page, Some(i), cx);
                this.menu = Some((i, e.position));
                cx.notify();
            }));
        let has_key = self.draft.key(page, i).is_some();
        if let Some(face) = face {
            d = d.when(has_key, |d| d.on_drag(DragKey { index: i, name }, |d: &DragKey, _, _, cx| cx.new(|_| d.clone()))).child(img(face).size_full().rounded(px(radius - 2.)));
        } else if !hint.is_empty() {
            d = d.flex().items_center().justify_center().text_color(rgb(MUTED)).child(hint);
        }
        d
    }

    /// One segment of the LCD strip, drawn as on the device; it selects the dial's press key.
    fn lcd_segment(&mut self, i: usize, dial: usize, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let page = self.page;
        let pic = self.draft.key(page, i).is_some().then(|| self.strip_face(i));
        div()
            .id(("lcd", dial))
            .w(px(width))
            .flex_none()
            .h(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded(px(4.))
            .bg(rgb(0x05070a))
            .border_2()
            .border_color(if self.sel == Some(i) { rgb(ACCENT) } else { rgb(0x000000) })
            .text_xs()
            .text_color(rgb(0xffffff))
            .cursor_pointer()
            .drag_over::<DragAction>(|s, _, _, _| s.border_color(rgb(ACCENT)).bg(rgb(0x14302a)))
            .on_drop(cx.listener(move |this, d: &DragAction, _, cx| this.assign(i, d, cx)))
            .map(|d| match pic {
                Some(pic) => d.child(img(pic).size_full().object_fit(ObjectFit::Contain)),
                None => d.child(format!("LCD {}", dial + 1)),
            })
            .on_click(cx.listener(move |this, _, _, cx| this.select_key(page, Some(i), cx)))
    }

    /// A dial's part of the LCD strip exactly as the device draws it (cached like `face`).
    fn strip_face(&mut self, i: usize) -> Arc<Image> {
        let cfg = self.draft.key(self.page, i);
        let ctx = context(&self.dev, self.page, i);
        let sig = format!("{ctx}|{}|{}", self.host.version.load(Ordering::SeqCst), serde_json::to_string(&cfg).unwrap_or_default());
        // Key indices stay below 64 (`Profile::validate`), so strip pictures go after them.
        if let Some((_, img)) = self.faces.get(&(i + 64)).filter(|f| f.0 == sig) {
            return img.clone();
        }
        let img = Arc::new(Image::from_bytes(ImageFormat::Png, render::encode_png(&self.host.render_strip(cfg, &ctx, 200, 100))));
        self.faces.insert(i + 64, (sig, img.clone()));
        img
    }

    /// Press key of the dial that key `i` belongs to.
    fn dial_press(&self, i: usize) -> Option<usize> {
        let (dials, dial0) = self.dials();
        let n = i.checked_sub(dial0).filter(|n| *n < dials * 3)?;
        Some(i - n % 3 + 1)
    }

    /// Whether key `i` of the current page holds an action for a whole dial.
    fn is_dial(&self, i: usize) -> bool {
        self.draft.key(self.page, i).is_some_and(|k| matches!(k.action, Action::Dial { .. }))
    }

    fn dial_only(&mut self, cx: &mut Context<Self>) {
        self.status = Some(("This action needs a whole dial: drop it on a dial or its LCD".into(), true));
        cx.notify();
    }

    /// A dial as on the device: turn left, press (the knob), turn right. A dial action uses all
    /// three, so then only the knob is shown.
    fn knob(&mut self, base: usize, cx: &mut Context<Self>) -> Div {
        if self.is_dial(base + 1) {
            return div().child(self.cell(base + 1, KEY, KEY / 2., "●", cx).border_4());
        }
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(self.cell(base, 44., 22., "↺", cx))
            .child(self.cell(base + 1, KEY, KEY / 2., "●", cx).border_4())
            .child(self.cell(base + 2, 44., 22., "↻", cx))
    }

    /// A dial no wider than a key, turn buttons under the knob, so it lines up with the column above.
    fn knob_stacked(&mut self, base: usize, cx: &mut Context<Self>) -> Div {
        if self.is_dial(base + 1) {
            return self.knob(base, cx);
        }
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(self.cell(base + 1, KEY, KEY / 2., "●", cx).border_4())
            .child(div().flex().gap_2().child(self.cell(base, 38., 19., "↺", cx)).child(self.cell(base + 2, 38., 19., "↻", cx)))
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


    // ---- screens ---------------------------------------------------------------------------

    /// Open a deck from the home screen.
    fn open_dev(&mut self, dev: String, cx: &mut Context<Self>) {
        self.dev_chosen = true;
        self.select_dev(dev, cx);
        self.screen = Screen::Device;
        self.nav = Nav::Keys;
        self.sel = None;
        self.sync_inputs(cx);
        cx.notify();
    }

    fn go_home(&mut self, cx: &mut Context<Self>) {
        self.screen = Screen::Home;
        self.sel = None;
        self.recording = false;
        self.menu = None;
        self.search.update(cx, |i, cx| i.set_text("", cx));
        cx.notify();
    }

    fn update_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let r = self.update.as_ref().filter(|_| !self.updating)?;
        Some(button("update", format!("Update to {}", r.version), true).on_click(cx.listener(|this, _, _, cx| this.install_update(cx))))
    }

    /// "Connected", with the battery of wireless decks: "Connected · 80%", "Connected · 80% charging".
    fn conn_text(&self, dev: &str, on: bool) -> String {
        match self.host.battery(dev) {
            _ if !on => "Not connected".into(),
            Some(b) => format!("Connected · {}%{}", b.percent, if b.charging { " charging" } else { "" }),
            None => "Connected".into(),
        }
    }

    /// Home: every known deck as a card, like the device list of Logi Options+.
    fn home(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let connected = self.host.devices();
        let mut cards = div().flex().flex_wrap().justify_center().items_end().gap(px(40.));
        // The remote deck is listed only while a phone or browser is really connected.
        let remotes = self.host.remotes.load(Ordering::SeqCst);
        let decks: Vec<String> = self.host.decks().into_iter().filter(|d| !d.is_empty() || remotes > 0).collect();
        let none = decks.is_empty();
        for (n, dev) in decks.into_iter().enumerate() {
            let on = dev.is_empty() || connected.contains(&dev);
            let name = if dev.is_empty() { "Remote deck".to_string() } else { dev.clone() };
            let state = if dev.is_empty() { if remotes == 1 { "Connected".to_string() } else { format!("{remotes} connected") } } else { self.conn_text(&dev, on) };
            let (profile, page) = (self.host.profile(&dev), self.host.page(&dev));
            let dials = self.host.layout(&dev).map_or(0, |l| l.dials);
            let screen = has_touch_strip(&dev);
            let hot = self.hovered.as_ref() == Some(&dev);
            // Room for the grown picture is reserved, so neighbours do not shift under the pointer.
            let w = (profile.cols as f32 * 32. + 24.) * GROW;
            // Several dials add a row under the keys, a touch strip one more.
            let below = if dials > 1 && profile.cols > 1 && dials * 3 <= profile.strip { if screen { 61. } else { 36. } } else { 0. };
            let h = (profile.rows as f32 * 32. + 24. + below) * GROW;
            let preview = div().min_w(px(w)).min_h(px(h)).flex().items_center().justify_center().when(!on, |d| d.opacity(0.4));
            let preview = if hot {
                let grow = Animation::new(Duration::from_millis(140)).with_easing(ease_in_out);
                preview.with_animation(("grow", n), grow, move |d, t| d.child(mini_deck(&profile, page, dials, screen, 1. + (GROW - 1.) * t))).into_any_element()
            } else {
                preview.child(mini_deck(&profile, page, dials, screen, 1.)).into_any_element()
            };
            let hover_dev = dev.clone();
            cards = cards.child(
                div()
                    .id(("deck", n))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_4()
                    .px_8()
                    .py_6()
                    .rounded(px(20.))
                    .cursor_pointer()
                    .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                        if *over {
                            this.hovered = Some(hover_dev.clone());
                        } else if this.hovered.as_ref() == Some(&hover_dev) {
                            this.hovered = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hovered = None;
                        this.open_dev(dev.clone(), cx)
                    }))
                    .child(preview)
                    .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(status_chip(on, state)),
            );
        }
        let status = self.status.clone().map(|(msg, err)| div().text_sm().text_color(rgb(if err { DANGER } else { OK })).child(msg));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_8()
                    .pt_6()
                    .flex_none()
                    .child(title("Hello"))
                    .child(div().flex_1())
                    .children(status)
                    .children((!self.missing.is_empty()).then(|| {
                        button("perms", "⚠ Permissions needed", false).text_color(rgb(WARN)).on_click(cx.listener(|this, _, _, cx| {
                            this.screen = Screen::Permissions;
                            cx.notify();
                        }))
                    }))
                    .children(self.update_button(cx))
                    .child(button("market", "Marketplace", false).on_click(cx.listener(|this, _, _, cx| this.open_market(cx))))
                    .child(button("settings", "⚙ Settings", false).on_click(cx.listener(|this, _, _, cx| {
                        this.screen = Screen::Settings;
                        this.status = None;
                        cx.notify();
                    }))),
            )
            .child(
                div().id("decks").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().items_center().p_8().child(
                    div()
                        .my_auto()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_6()
                        .child(cards)
                        .child(caption(if none {
                            "No deck connected. Plug one in over USB, or connect a phone with the details in Settings."
                        } else {
                            "Plug in a Stream Deck–style device over USB and it shows up here."
                        })),
                ),
            )
            .into_any_element()
    }

    /// Updates, phone pairing and Discord status.
    fn settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let card = |name: &str| div().flex().flex_col().gap_3().p_5().rounded(px(14.)).bg(rgb(PANEL)).child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(name.to_string()));
        let status = self.status.clone().map(|(msg, err)| div().text_sm().text_color(rgb(if err { DANGER } else { OK })).child(msg));
        let check = button("check-update", if self.checking { "Checking…" } else { "Check for updates" }, false)
            .on_click(cx.listener(|this, _, _, cx| this.check_update(cx)));
        let updates = card("Updates")
            .child(caption(&format!("OpenDeck OS {}", crate::update::current())))
            .child(div().flex().items_center().gap_3().child(check).children(self.update_button(cx)))
            .children(status);
        let remote = card("Remote deck")
            .child(caption("Connect a phone or browser with these details. The remote deck appears on the home screen while it is connected."))
            .child(div().text_sm().child(self.remote.clone()));
        let discord = card("Discord").child(self.discord_status(cx));
        let top = div()
            .flex()
            .items_center()
            .gap_3()
            .px_6()
            .pt_5()
            .pb_2()
            .flex_none()
            .child(icon_btn("back", "←").size(px(36.)).text_xl().on_click(cx.listener(|this, _, _, cx| {
                this.status = None;
                this.go_home(cx)
            })))
            .child(title("Settings"));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(top)
            .child(
                div().id("settings").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().items_center().p_8().child(
                    div().w(px(640.)).flex().flex_col().gap_4().child(updates).child(remote).child(discord),
                ),
            )
            .into_any_element()
    }

    /// Elgato Marketplace: search, open a plugin's page, then install the file downloaded there.
    fn market_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let status = self.status.clone().map(|(msg, err)| div().text_sm().text_color(rgb(if err { DANGER } else { OK })).child(msg));
        let m = &self.market;
        let free = m.free_only;
        let top = div()
            .flex()
            .items_center()
            .gap_3()
            .px_6()
            .pt_5()
            .pb_2()
            .flex_none()
            .child(icon_btn("back", "←").size(px(36.)).text_xl().on_click(cx.listener(|this, _, _, cx| {
                this.status = None;
                match this.market.back {
                    Screen::Device => {
                        this.screen = Screen::Device;
                        cx.notify();
                    }
                    _ => this.go_home(cx),
                }
            })))
            .child(title("Marketplace"))
            .child(div().flex_1())
            .children(status);
        let bar = |text: String| div().flex().items_center().gap_3().p_4().rounded_lg().bg(rgb(PANEL)).border_1().border_color(rgb(ACCENT)).child(div().flex_1().min_w_0().text_sm().child(text));
        let step = if let Some(file) = &m.found {
            let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            Some(
                bar(format!("Downloaded {name}. Plugins are programs that run as your user: install it only if you trust its maker."))
                    .child(button("found-install", "Install", true).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(f) = this.market.found.take() {
                            this.install_from(f, cx);
                        }
                    })))
                    .child(button("found-ignore", "Ignore", false).on_click(cx.listener(|this, _, _, cx| {
                        this.market.found = None;
                        cx.notify();
                    }))),
            )
        } else {
            m.waiting.as_ref().map(|(name, _)| {
                bar(format!("Waiting for {name}. In your browser, sign in to Elgato, get the plugin, then choose Download in the menu next to “Open in Stream Deck”. Once the file is in your download folder you can install it here."))
                    .child(button("wait-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                        this.market.waiting = None;
                        cx.notify();
                    })))
            })
        };
        let find = div().flex().items_center().gap_3().child(div().flex_1().child(m.query.clone())).child(button("free", "Free only", free).on_click(cx.listener(|this, _, _, cx| {
            this.market.free_only = !this.market.free_only;
            this.search_market(false, cx);
        })));
        let mut col = div().w(px(720.)).flex().flex_col().gap_3().children(step).child(find);
        col = col.child(caption(&match (&m.error, m.loading) {
            (Some(e), _) => e.clone(),
            (None, true) if m.products.is_empty() => "Searching…".into(),
            _ => format!("{} plugin(s), most downloaded first. “Likely protected” plugins probably run only in Elgato's own app.", m.total),
        }));
        if cfg!(target_os = "linux") {
            col = col.child(caption("The Marketplace has no Linux plugins. Some made for Mac and Windows still work here if they are written in Node.js."));
        }
        for (n, p) in m.products.iter().enumerate() {
            let mut facts = vec![p.author.clone(), p.price.clone(), p.os.join(", ")];
            facts.retain(|f| !f.is_empty());
            let warn = (p.likely_protected.then_some("Likely protected"), (!cfg!(target_os = "linux") && !p.for_this_os()).then_some("Not for this system"));
            let (name, url) = (p.name.clone(), p.url.clone());
            // About two lines.
            let mut short: String = p.summary.chars().take(165).collect();
            if short.len() < p.summary.len() {
                short.truncate(short.rfind(' ').unwrap_or(short.len()));
                short.push('…');
            }
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(PANEL))
                    .child(icon_or_glyph(m.icons.get(&p.id).cloned().map(Into::into), "•", 48.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_base().font_weight(FontWeight::SEMIBOLD).truncate().child(p.name.clone()))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(caption(&facts.join(" · ")))
                                    .children([warn.0, warn.1].into_iter().flatten().map(|w| caption(w).text_color(rgb(WARN)))),
                            )
                            .child(caption(&short).line_clamp(2)),
                    )
                    .child(button(("get", n), "Get ↗", false).flex_none().on_click(cx.listener(move |this, _, _, cx| {
                        let Some(dir) = market::downloads_dir() else { return };
                        this.market.found = None;
                        this.market.waiting = Some((name.clone(), Downloads::new(dir)));
                        this.status = None;
                        cx.open_url(&url);
                        cx.notify();
                    }))),
            );
        }
        if !m.products.is_empty() && m.products.len() < m.total {
            let text = if m.loading { "Loading…" } else { "Show more" };
            col = col.child(div().flex().justify_center().child(button("more", text, false).on_click(cx.listener(|this, _, _, cx| this.search_market(true, cx)))));
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(top)
            .child(div().id("market").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().items_center().p_8().child(col))
            .into_any_element()
    }

    /// What Discord shows under "Playing OpenDeck OS" (Rich Presence).
    fn discord_status(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let cur = discord::presence();
        let mut row = div().flex().items_center().gap_2().child(caption(if discord::client_id().is_some() { "Discord status" } else { "Discord status (no client ID set)" }));
        for (i, st) in discord::Status::ALL.into_iter().enumerate() {
            let name = match st {
                discord::Status::Off => "Off",
                discord::Status::Plain => "Playing only",
                discord::Status::Profile => "Profile",
                discord::Status::Page => "Profile · Page",
                discord::Status::Custom => "Custom",
            };
            row = row.child(button(("discord", i), name, cur.status == st).text_xs().on_click(cx.listener(move |_, _, _, cx| {
                discord::set_presence(discord::Presence { status: st, ..discord::presence() });
                cx.notify();
            })));
        }
        row.when(cur.status == discord::Status::Custom, |r| r.child(div().w(px(220.)).child(self.discord_text.clone())))
    }

    /// What each missing permission is for, with buttons to ask for it.
    fn perms_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div().flex().flex_col().gap_3().w(px(520.));
        for (i, p) in Perm::ALL.into_iter().enumerate() {
            let ok = !self.missing.contains(&p);
            let mut row = div()
                .flex()
                .items_center()
                .gap_4()
                .p_4()
                .rounded_lg()
                .bg(rgb(PANEL))
                .border_1()
                .border_color(rgb(LINE))
                .child(div().flex_1().min_w_0().flex().flex_col().gap_1().child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(p.title())).child(caption(p.why())));
            if ok {
                row = row.child(status_chip(true, "Allowed"));
            } else {
                row = row
                    .child(button(("perm-ask", i), "Allow", true).on_click(cx.listener(move |_, _, _, _| p.request())))
                    .child(button(("perm-open", i), "Open Settings", false).on_click(cx.listener(move |_, _, _, _| p.open_settings())));
            }
            list = list.child(row);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_6()
            .p_8()
            .child(title("Permissions"))
            .child(caption("OpenDeck OS needs these macOS permissions. Turn the app on in System Settings, then come back: this screen closes by itself."))
            .child(list)
            .child(caption("If a deck still does not show up after allowing Input Monitoring, quit and reopen the app."))
            .child(button("perm-later", "Later", false).on_click(cx.listener(|this, _, _, cx| {
                this.screen = Screen::Home;
                cx.notify();
            })))
            .into_any_element()
    }

    /// Profiles as tabs in the top right (Logi Options+ puts its app profiles there).
    fn profile_tabs(&mut self, cx: &mut Context<Self>) -> AnyElement {
        if self.dev.is_empty() {
            return div().into_any_element();
        }
        let (names, active) = self.host.profiles(&self.dev);
        let mut row = div().flex().items_center().gap_1();
        for (i, n) in names.into_iter().enumerate() {
            let on = i == active;
            row = row.child(
                div()
                    .id(("prof", i))
                    .px_3()
                    .pt_1()
                    .pb(px(6.))
                    .cursor_pointer()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(if on { FG } else { MUTED }))
                    .border_b_2()
                    .border_color(rgb(if on { ACCENT } else { BG }))
                    .hover(|s| s.text_color(rgb(FG)))
                    .child(n)
                    .on_click(cx.listener(move |this, _, _, cx| this.select_profile(i, cx)))
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, e: &MouseDownEvent, _, cx| this.open_prof_menu(Some(i), e.position, cx))),
            );
        }
        row.child(icon_btn("add-prof", "+").ml_2().on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| this.open_prof_menu(None, e.position, cx))))
            .into_any_element()
    }

    fn nav_item(&self, nav: Nav, g: &'static str, text: &'static str, cx: &mut Context<Self>) -> Stateful<Div> {
        let on = self.nav == nav;
        div()
            .id(("nav", nav as usize))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .when(on, |d| d.bg(rgb(ACCENT)).text_color(rgb(ON_ACCENT)))
            .when(!on, |d| d.hover(|s| s.bg(rgb(HOVER))))
            .child(div().w(px(18.)).flex().justify_center().child(g))
            .child(text)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.nav = nav;
                this.menu = None;
                cx.notify();
            }))
    }

    /// One deck: back + name on top, sections on the left, the deck in the middle, settings on the right.
    fn device_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let remote = self.dev.is_empty();
        let name = if remote { "Remote deck".to_string() } else { self.dev.clone() };
        let top = div()
            .flex()
            .items_center()
            .gap_3()
            .px_6()
            .pt_5()
            .pb_2()
            .flex_none()
            .child(icon_btn("back", "←").size(px(36.)).text_xl().on_click(cx.listener(|this, _, _, cx| this.go_home(cx))))
            .child(title(name))
            .child(div().flex_1())
            .child(self.profile_tabs(cx));
        let side = div()
            .w(px(180.))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .px_4()
            .pt_10()
            .child(self.nav_item(Nav::Keys, "▦", "Keys", cx))
            .child(self.nav_item(Nav::Pages, "❐", "Pages", cx))
            .child(self.nav_item(Nav::Profile, "≡", if remote { "Layout" } else { "Profile & layout" }, cx));
        let body = match self.nav {
            Nav::Keys => div().flex_1().min_w_0().flex().child(div().flex_1().min_w_0().flex().flex_col().child(self.canvas(cx))).child(self.panel(cx)).into_any_element(),
            Nav::Pages => self.pages_view(cx),
            Nav::Profile => self.profile_view(cx),
        };
        let connected = remote || self.host.devices().contains(&self.dev);
        let save = if let Some((msg, err)) = self.status.clone() {
            div().text_sm().text_color(rgb(if err { DANGER } else { OK })).child(msg)
        } else if self.draft != self.base {
            div().text_sm().text_color(rgb(MUTED)).child("Saving…")
        } else {
            div().text_sm().text_color(rgb(MUTED)).child("All changes saved")
        };
        let bottom = div()
            .flex()
            .items_center()
            .gap_3()
            .px_6()
            .pb_5()
            .pt_2()
            .flex_none()
            .child(status_chip(connected, if remote { "Remote deck".to_string() } else { self.conn_text(&self.dev, connected) }))
            .child(save)
            .child(div().flex_1())
            .children(self.update_button(cx))
            .when(self.nav == Nav::Keys, |d| d.child(div().w(px(260.)).child(self.search.clone())));
        div().size_full().flex().flex_col().child(top).child(div().flex().flex_1().min_h_0().child(side).child(body)).child(bottom).into_any_element()
    }

    fn canvas(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).text().to_string();
        let base = div().id("canvas").flex_1().min_h_0().overflow_scroll();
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
        // Screens are framed black and square-cornered; keys are rounded, dials round.
        let side_lcd = self.host.layout(&self.dev).is_some_and(|l| l.lcd.is_some());
        let touch_points = has_touch_points(&self.dev);
        let mut deck = div().flex().items_center().p(px(22.)).rounded(px(26.)).bg(rgb(0x0b0b0b)).border_1().border_color(rgb(0x262626)).shadow_2xl().child(grid);
        if plain > 0 {
            let mut col = div().flex().flex_col().gap(px(14.)).ml(px(22.)).pl(px(22.)).border_l_1().border_color(rgb(0x262626));
            if side_lcd {
                col = col.p_2().rounded(px(8.)).bg(rgb(0x000000)).border_1().border_color(rgb(SCREEN_FRAME));
            }
            for n in 0..plain {
                col = col.child(if side_lcd {
                    self.cell(grid_keys + n, KEY, 4., "LCD", cx)
                } else if touch_points {
                    self.cell(grid_keys + n, 44., 22., "•", cx)
                } else {
                    self.key_cell(grid_keys + n, cx)
                });
            }
            deck = deck.child(col);
        }
        // An upright deck (one column, AU05) has its dial on top; otherwise one dial sits beside the
        // keys and several sit in a row under them (AKP05/N4).
        if dials == 1 && cols == 1 {
            deck = div().flex().flex_col().items_center().gap(px(22.)).p(px(22.)).rounded(px(26.)).bg(rgb(0x0b0b0b)).border_1().border_color(rgb(0x262626)).shadow_2xl().child(self.knob(dial0, cx)).child(deck.p_0().border_0().shadow_none());
        } else if dials == 1 {
            deck = deck.child(div().ml(px(22.)).child(self.knob(dial0, cx)));
        } else if dials > 1 && has_touch_strip(&self.dev) {
            // Stream Deck +: keys, then the touch strip, then the dials, in shared columns.
            let pitch = cols as f32 * (KEY + 14.) / dials as f32;
            let mut screen = div().flex().gap_1().p_1().rounded(px(8.)).bg(rgb(0x000000)).border_2().border_color(rgb(SCREEN_FRAME));
            let mut row = div().flex();
            for d in 0..dials {
                screen = screen.child(self.lcd_segment(dial0 + d * 3 + 1, d, pitch - 4., cx));
                row = row.child(div().w(px(pitch)).flex_none().flex().justify_center().child(self.knob_stacked(dial0 + d * 3, cx)));
            }
            deck = div().flex().flex_col().items_center().gap(px(18.)).p(px(22.)).rounded(px(26.)).bg(rgb(0x0b0b0b)).border_1().border_color(rgb(0x262626)).shadow_2xl().child(deck.p_0().border_0().shadow_none()).child(screen).child(row);
        } else if dials > 1 {
            let mut row = div().flex().gap(px(22.)).justify_center();
            for d in 0..dials {
                row = row.child(self.knob(dial0 + d * 3, cx));
            }
            deck = div().flex().flex_col().items_center().gap(px(18.)).p(px(22.)).rounded(px(26.)).bg(rgb(0x0b0b0b)).border_1().border_color(rgb(0x262626)).shadow_2xl().child(deck.p_0().border_0().shadow_none()).child(row);
        }
        // Auto margins rather than centring: centred when it fits, scrollable (not clipped) when not.
        base.flex()
            .items_start()
            .p_6()
            .child(div().mx_auto().flex_none().min_h_full().justify_center().flex().flex_col().items_center().gap_8().child(deck).child(self.page_bar(cx)))
            .into_any_element()
    }

    /// Page switcher under the deck: named pages instead of anonymous dots.
    fn page_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let n = self.draft.pages.len();
        let page = self.page;
        let mut tabs = div().flex().flex_wrap().items_center().gap_1();
        for (i, p) in self.draft.pages.iter().enumerate() {
            let on = i == page;
            tabs = tabs.child(
                div()
                    .id(("pg", i))
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .cursor_pointer()
                    .text_sm()
                    .when(on, |d| d.bg(rgb(FG)).text_color(rgb(ON_ACCENT)).font_weight(FontWeight::SEMIBOLD))
                    .when(!on, |d| d.text_color(rgb(MUTED)).hover(|s| s.bg(rgb(HOVER)).text_color(rgb(FG))))
                    .child(p.name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| this.select_page(i, cx))),
            );
        }
        div()
            .flex()
            .items_center()
            .gap_1()
            .p_1()
            .max_w(px(760.))
            .rounded_2xl()
            .bg(rgb(PANEL))
            .child(icon_btn("prev", "‹").on_click(cx.listener(move |this, _, _, cx| this.select_page((page + n - 1) % n, cx))))
            .child(tabs)
            .child(icon_btn("next", "›").on_click(cx.listener(move |this, _, _, cx| this.select_page((page + 1) % n, cx))))
            .child(div().w(px(1.)).h(px(18.)).mx_1().bg(rgb(LINE)))
            .child(icon_btn("add-page", "+").on_click(cx.listener(|this, _, _, cx| this.add_page(cx))))
    }

    fn pages_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let mut list = div().flex().flex_col().gap_1();
        for (i, p) in self.draft.pages.iter().enumerate() {
            let on = i == self.page;
            let apps = if p.apps.is_empty() { "Manual".to_string() } else { format!("Auto · {}", p.apps.join(", ")) };
            list = list.child(
                div()
                    .id(("pgrow", i))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .cursor_pointer()
                    .bg(rgb(if on { RAISED } else { PANEL }))
                    .border_1()
                    .border_color(rgb(if on { ACCENT } else { PANEL }))
                    .hover(|s| s.bg(rgb(RAISED)))
                    .child(div().w(px(24.)).text_sm().text_color(rgb(MUTED)).child(format!("{}", i + 1)))
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).child(p.name.clone()))
                    .child(div().max_w(px(280.)).truncate().text_xs().text_color(rgb(MUTED)).child(apps))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_page(i, cx))),
            );
        }
        let card = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_5()
            .rounded_xl()
            .bg(rgb(PANEL))
            .child(section("Name"))
            .child(self.page_name.clone())
            .child(section("Show automatically while these apps are in front"))
            .child(self.app_chips(AppTarget::Page, cx))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt_3()
                    .child(button("pg-left", "↑ Move up", false).on_click(cx.listener(|this, _, _, cx| this.move_page(-1, cx))))
                    .child(button("pg-right", "↓ Move down", false).on_click(cx.listener(|this, _, _, cx| this.move_page(1, cx))))
                    .child(div().flex_1())
                    .child(button("del-page", "Delete page", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_page(cx)))),
            );
        div()
            .id("pages")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .px_8()
            .py_4()
            .child(
                div()
                    .max_w(px(720.))
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(div().text_xl().font_weight(FontWeight::BOLD).child("Pages"))
                            .child(div().flex_1())
                            .child(button("add-page", "+ Add page", true).on_click(cx.listener(|this, _, _, cx| this.add_page(cx)))),
                    )
                    .child(list)
                    .child(card),
            )
            .into_any_element()
    }

    fn profile_view(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let remote = self.dev.is_empty();
        let card = |t: &str| div().flex().flex_col().gap_2().p_5().rounded_xl().bg(rgb(PANEL)).child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(t.to_string()));
        let mut col = div().max_w(px(720.)).flex().flex_col().gap_4();
        if remote {
            col = col.child(card("Profile").child(caption("The remote deck (iPhone/iPad) has a single profile.")));
        } else {
            col = col.child(
                card("Profile")
                    .child(section("Name"))
                    .child(self.profile_name.clone())
                    .child(section("Switch to this profile while these apps are in front"))
                    .child(self.app_chips(AppTarget::Profile, cx)),
            );
        }
        let wp = self.draft.background.clone();
        let lcd = self.host.layout(&self.dev).and_then(|l| l.lcd);
        let wp_name = wp.as_deref().map(|p| std::path::Path::new(p).file_name().map_or(p.to_string(), |n| n.to_string_lossy().into_owned()));
        col = col.child(
            card("Wallpaper")
                .child(caption("A picture spread over the keys. Keys without a colour of their own show it through."))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().truncate().text_sm().text_color(rgb(if wp.is_some() { FG } else { MUTED })).child(wp_name.unwrap_or_else(|| "None".into())))
                        .child(button("wp-pick", "Choose image…", false).on_click(cx.listener(|this, _, _, cx| this.pick_wallpaper(cx))))
                        .when(wp.is_some(), |d| {
                            d.child(button("wp-clear", "Remove", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| {
                                this.draft.background = None;
                                cx.notify();
                            })))
                        }),
                )
                .when_some(lcd.filter(|_| wp.is_some()), |c, l| {
                    let st = match self.host.logo_state(&self.dev) {
                        Some(LogoWrite::Pending | LogoWrite::Writing) => Some(("Writing to the deck… do not unplug it.".to_string(), WARN)),
                        Some(LogoWrite::Done(Ok(()))) => Some(("Written. Replug the deck if the gaps still show the old picture.".to_string(), MUTED)),
                        Some(LogoWrite::Done(Err(e))) => Some((format!("Writing failed: {e}"), DANGER)),
                        None => None,
                    };
                    c.child(section("Between the keys"))
                        .child(caption(&format!(
                            "This deck is one {}×{} screen; the gaps between keys show its boot logo. Set the same picture there so the wallpaper fills the whole screen.",
                            l.w, l.h
                        )))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(button("wp-export", "Export for StreamDock app…", false).on_click(cx.listener(|this, _, _, cx| this.export_wallpaper(cx))))
                                .child(
                                    button("wp-logo", "⚠ Write to deck (experimental)…", false)
                                        .text_color(rgb(WARN))
                                        .on_click(cx.listener(|this, _, window, cx| this.write_logo(window, cx))),
                                ),
                        )
                        .child(caption("Writing to the deck is experimental: it changes the deck's stored boot logo. The StreamDock app is the safe way."))
                        .child(section("Line up keys with the picture between them"))
                        .child(caption("Once the boot logo shows this picture, nudge until the keys continue it without a seam. If the picture in the keys looks larger or smaller than between them, fix its size first. Changes show on the deck at once; the boot logo is not written again."))
                        .children([(0, "Left / right", "←", "→"), (1, "Up / down", "↑", "↓"), (2, "Columns", "closer", "wider"), (3, "Rows", "closer", "wider"), (4, "Picture in keys", "bigger", "smaller")].map(|(i, name, less, more)| {
                            let v = self.draft.lcd_fit[i];
                            div()
                                .flex()
                                .items_center()
                                .gap_3()
                                .text_sm()
                                .child(name)
                                .child(div().flex_1())
                                .child(button(("fit-", i * 2), less, false).on_click(cx.listener(move |this, _, _, cx| this.nudge_fit(i, -1, cx))))
                                .child(div().w(px(40.)).flex().justify_center().child(format!("{v:+}")))
                                .child(button(("fit+", i * 2 + 1), more, false).on_click(cx.listener(move |this, _, _, cx| this.nudge_fit(i, 1, cx))))
                        }))
                        .when(self.draft.lcd_fit != [0; 5], |c| {
                            c.child(div().flex().child(button("fit-reset", "Reset", false).on_click(cx.listener(|this, _, _, cx| this.nudge_fit(0, 0, cx)))))
                        })
                        .when_some(st, |c, (t, color)| c.child(div().text_sm().text_color(rgb(color)).child(t)))
                }),
        );
        col = col.child(
            card("Layout")
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_sm()
                        .child("Side keys")
                        .child(div().flex_1())
                        .child(icon_btn("strip-", "−").bg(rgb(RAISED)).on_click(cx.listener(|this, _, _, cx| this.change_strip(-1, cx))))
                        .child(div().w(px(28.)).flex().justify_center().child(self.draft.strip.to_string()))
                        .child(icon_btn("strip+", "+").bg(rgb(RAISED)).on_click(cx.listener(|this, _, _, cx| this.change_strip(1, cx)))),
                )
                .child(caption("Extra keys beside the grid: side strips, buttons and dials.")),
        );
        if !remote {
            col = col.child(
                card("Delete profile")
                    .child(caption("Removes this profile and all of its pages from the deck."))
                    .child(div().flex().pt_1().child(button("del-prof", "Delete profile", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_profile(cx))))),
            );
        }
        div().id("profile").flex_1().min_w_0().overflow_y_scroll().px_8().py_4().child(col).into_any_element()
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
                    .rounded_lg()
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

    /// Right panel of the Keys section: the selected key on top, the action library below.
    fn panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let dir = self.plugins_dir.clone();
        div()
            .w(px(340.))
            .flex_none()
            .mr_4()
            .mb_2()
            .flex()
            .flex_col()
            .rounded_xl()
            .bg(rgb(PANEL))
            .overflow_hidden()
            .child(div().id("panel").flex_1().min_h_0().overflow_y_scroll().child(self.inspector(cx)).child(self.actions(cx)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .p_3()
                    .border_t_1()
                    .border_color(rgb(LINE))
                    .child(button("market", "Marketplace", false).on_click(cx.listener(|this, _, _, cx| this.open_market(cx))))
                    .child(button("install", "Install plugin…", false).on_click(cx.listener(|this, _, _, cx| this.install_plugin(cx))))
                    .child(button("plugins-dir", "Plugin folder", false).on_click(move |_, _, _| {
                        let _ = std::fs::create_dir_all(&dir);
                        let _ = open::that(&dir);
                    })),
            )
    }

    fn actions(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let q = self.filter.read(cx).text().trim().to_lowercase();
        let matches = |cat: &str, name: &str| q.is_empty() || name.to_lowercase().contains(&q) || cat.to_lowercase().contains(&q);
        let cat = self.host.catalog();

        // (category, icon, warning, rows); a row is (action, icon, fallback glyph, tooltip)
        type Row = (DragAction, Option<ImageSource>, &'static str, String);
        type Group = (String, Option<PathBuf>, Option<String>, Vec<Row>);
        let mut groups: Vec<Group> = vec![];
        let has_dials = self.dials().0 > 0;
        for group in BUILTIN_GROUPS {
            let rows: Vec<Row> = BUILTINS
                .iter()
                .filter(|b| b.3 == group && matches(group, b.1) && (group != DIAL_GROUP || has_dials))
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

        let hint = if self.sel.is_some() { "Click an action to put it on the selected key, or drag it onto any key." } else { "Drag an action onto a key." };
        let mut list = div().flex().flex_col().pb_3().child(div().flex().flex_col().gap_2().px_4().pt_4().pb_2().child(section("Actions")).child(self.filter.clone()).child(caption(hint)));
        for (gi, (name, icon, warn, rows)) in groups.into_iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            let plugin = gi >= BUILTIN_GROUPS.len();
            let open = !self.collapsed.contains(&name) || !q.is_empty();
            let key = name.clone();
            list = list.child(
                div()
                    .id(("cat", gi))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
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
                list = list.child(div().px_4().pl(px(34.)).pb_1().text_xs().text_color(rgb(WARN)).child(w));
            }
            if !open {
                continue;
            }
            if !plugin {
                // Built-in actions look like the keys they make: a picture with its name below.
                let mut tiles = div().flex().flex_wrap().px_3().pb_2();
                for (ri, (drag, icon, g, _)) in rows.into_iter().enumerate() {
                    let click = drag.clone();
                    tiles = tiles.child(
                        div()
                            .id(("act", gi * 1000 + ri))
                            .w(relative(1. / 3.))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(6.))
                            .px_1()
                            .py_2()
                            .rounded_lg()
                            .cursor_grab()
                            .hover(|s| s.bg(rgb(HOVER)))
                            .active(|s| s.bg(rgb(LINE)))
                            .on_drag(drag.clone(), |d: &DragAction, _, _, cx| cx.new(|_| d.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(i) = this.sel {
                                    this.assign(i, &click, cx);
                                }
                            }))
                            .child(icon_or_glyph(icon, g, 52.))
                            .child(div().w_full().text_xs().text_center().truncate().child(drag.name.clone())),
                    );
                }
                list = list.child(tiles);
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
                        .mx_2()
                        .pl(px(22.))
                        .pr_3()
                        .py(px(6.))
                        .rounded_md()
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
            list = list.child(div().px_4().py_1().text_xs().text_color(rgb(DANGER)).child(format!("{}: {err}", dir.file_name().unwrap_or_default().to_string_lossy())));
        }
        list
    }

    fn inspector(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let panel = div().flex().flex_col().gap_2().p_4().border_b_1().border_color(rgb(LINE));
        let Some(sel) = self.sel else {
            return panel
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child("No key selected"))
                .child(caption("Click a key on the deck to change what it does and how it looks."))
                .into_any_element();
        };
        let grid_keys = self.draft.cols * self.draft.rows;
        let (dials, dial0) = self.dials();
        let where_ = if dials > 0 && sel >= dial0 && sel < dial0 + dials * 3 {
            let d = (sel - dial0) / 3;
            let part = ["turn left", "press", "turn right"][(sel - dial0) % 3];
            match (dials == 1, self.is_dial(sel)) {
                (true, true) => "Knob".to_string(),
                (true, false) => format!("Knob · {part}"),
                (false, true) => format!("Dial {}", d + 1),
                (false, false) => format!("Dial {} · {part}", d + 1),
            }
        } else if sel >= grid_keys {
            format!("Side key {}", sel - grid_keys + 1)
        } else {
            format!("Key {}", sel + 1)
        };
        let Some(key) = self.selected().cloned() else {
            return panel
                .child(div().text_base().font_weight(FontWeight::SEMIBOLD).child(where_))
                .child(caption("Empty. Pick an action below, or drag one onto the key."))
                .into_any_element();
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

        let mut p = panel.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .pb_1()
                .child(icon_or_glyph(icon, glyph_txt, 40.))
                .child(div().flex_1().min_w_0().flex().flex_col().child(div().text_base().font_weight(FontWeight::SEMIBOLD).truncate().child(title)).child(caption(&format!("{subtitle} · {where_}"))))
                .child(button("del-key", "Remove", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_key(cx)))),
        );

        // What the key does.
        let dial_keys = kind == Kind::Dial(DialControl::Keys);
        if dial_keys {
            let mut parts = div().flex().gap_2();
            for (n, t) in ["↺ Turn left", "● Press", "↻ Turn right"].into_iter().enumerate() {
                parts = parts.child(button(("dial-part", n), t, n == self.dial_part).on_click(cx.listener(move |this, _, _, cx| {
                    this.dial_part = n;
                    this.recording = false;
                    this.sync_inputs(cx);
                    cx.notify();
                })));
            }
            p = p.child(parts);
        }
        if kind.has_text() || dial_keys {
            let hint = match kind {
                Kind::Dial(_) => "Shortcut for this part of the dial, e.g. ctrl+z. Each step of a turn sends it once.",
                Kind::Url => "URL (https://… or mailto:…)",
                Kind::Hotkey => "Keys, e.g. cmd+shift+4, ctrl+c, f5, ralt, playpause",
                Kind::Discord(_) => "Shortcut bound to this in Discord → Settings → Keybinds. To make it work in games, add a keybind there and press this deck key while it records.",
                Kind::App => "App to open",
                _ => "Command (runs on this computer)",
            };
            p = p.child(section("Action")).child(caption(hint));
            if dial_keys || matches!(kind, Kind::Hotkey | Kind::Discord(_)) {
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
                        .child("● Press keys… (click to cancel)")
                        .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.record_key(&ev.keystroke, cx)))
                        .on_modifiers_changed(cx.listener(|this, ev: &ModifiersChangedEvent, _, cx| this.record_mods(&ev.modifiers, cx)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.recording = false;
                            cx.notify();
                        }))
                } else {
                    button("rec", "● Record", false).on_click(cx.listener(|this, _, window, cx| {
                        this.recording = true;
                        this.rec_mods.clear();
                        window.focus(&this.rec_focus);
                        cx.notify();
                    }))
                };
                p = p.child(div().flex().gap_2().items_center().child(div().flex_1().min_w_0().child(self.value.clone())).child(rec));
            } else if kind == Kind::App {
                let v = self.value.read(cx).text().to_string();
                let name = std::path::Path::new(&v).file_stem().map_or(v.clone(), |s| s.to_string_lossy().into_owned());
                p = p.child(
                    div()
                        .id("app-choose")
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(RAISED))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .text_sm()
                        .child(div().flex_1().truncate().text_color(rgb(if v.is_empty() { MUTED } else { FG })).child(if v.is_empty() { "Choose an app…".to_string() } else { name }))
                        .child("▾")
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| this.open_app_pick(AppTarget::Action, e.position, window, cx))),
                );
            } else {
                p = p.child(self.value.clone());
            }
        }
        if let Action::Page { page: target } = key.action {
            let mut pg = div().flex().flex_wrap().gap_2();
            for (i, pgc) in self.draft.pages.iter().enumerate() {
                pg = pg.child(button(("target", i), pgc.name.clone(), i == target).on_click(cx.listener(move |this, _, _, cx| this.set_target_page(i, cx))));
            }
            p = p.child(section("Go to")).child(pg);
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
            p = p.child(section("Switch to")).child(pg);
        }
        if let Action::Plugin { settings, .. } = &key.action {
            match &plugin_def {
                Some(a) => {
                    if !a.tooltip.is_empty() {
                        p = p.child(div().text_sm().text_color(rgb(MUTED)).child(a.tooltip.clone()));
                    }
                    if a.pi.is_some() && self.web.is_some() {
                        p = p.child(div().flex().child(button("pi", "Open action settings ↗", true).on_click(cx.listener(|this, _, _, cx| this.open_inspector(cx)))));
                    } else if a.pi.is_none() {
                        p = p.child(caption("This action has no settings."));
                    }
                    let mut s = serde_json::to_string(settings).unwrap_or_default();
                    if s.len() > 300 {
                        s = format!("{}…", s.chars().take(300).collect::<String>());
                    }
                    p = p.child(section("Settings")).child(div().text_xs().text_color(rgb(MUTED)).font_family("monospace").child(s));
                }
                None => p = p.child(div().text_sm().text_color(rgb(WARN)).child("Install the plugin that provides this action to use it.")),
            }
        } else {
            p = p.child(caption(&describe(&key.action, &self.draft.pages)));
        }

        // How the key looks.
        let mut sw = div().flex().flex_wrap().gap_1();
        for (n, c) in PALETTE.iter().enumerate() {
            let col = [(c >> 16) as u8, (c >> 8) as u8, *c as u8];
            sw = sw.child(
                div()
                    .id(("sw", n))
                    .size(px(22.))
                    .rounded_full()
                    .bg(rgb(*c))
                    .border_2()
                    .border_color(if key.color == col { rgb(ACCENT) } else { rgb(0x444444) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_color(col, cx))),
            );
        }
        p.child(section("Title"))
            .child(self.label.clone())
            .child(section("Background"))
            .child(sw)
            .child(div().w(px(110.)).child(self.hex.clone()))
            .child(section("Image"))
            .child(self.icon.clone())
            .into_any_element()
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Clicking elsewhere ends recording.
        if self.recording && !self.rec_focus.is_focused(window) && window.focused(cx).is_some() {
            self.recording = false;
        }
        let screen = match self.screen {
            Screen::Home => self.home(cx),
            Screen::Settings => self.settings(cx),
            Screen::Market => self.market_view(cx),
            Screen::Device => self.device_view(cx),
            Screen::Permissions => self.perms_view(cx),
        };
        div().size_full().bg(rgb(BG)).text_color(rgb(FG)).child(screen).children(self.context_menu(cx)).children(self.profile_menu(cx)).children(self.app_picker(cx))
    }
}

/// The modifiers held now, with the physical side (left/right) where the platform tells it.
fn held_mods(m: &Modifiers) -> Vec<Mod> {
    let on = [(m.control, Modifier::Ctrl), (m.alt, Modifier::Alt), (m.shift, Modifier::Shift), (m.platform, Modifier::Meta)];
    let sides = held_sides();
    let mut out = vec![];
    for (i, (down, kind)) in on.into_iter().enumerate() {
        if !down {
            continue;
        }
        match sides.map(|s| s[i]) {
            Some((true, false)) => out.push((kind, Side::Left)),
            Some((false, true)) => out.push((kind, Side::Right)),
            Some((true, true)) => out.extend([(kind, Side::Left), (kind, Side::Right)]),
            _ => out.push((kind, Side::Either)),
        }
    }
    out
}

/// (left, right) held for ctrl, alt, shift, cmd/win. macOS: the device bits of the event being handled.
#[cfg(target_os = "macos")]
fn held_sides() -> Option<[(bool, bool); 4]> {
    let mtm = objc2::MainThreadMarker::new()?;
    let ev = objc2_app_kit::NSApplication::sharedApplication(mtm).currentEvent()?;
    let f = ev.modifierFlags().0;
    // NX_DEVICE*KEYMASK from IOKit's IOLLEvent.h.
    let b = |mask: usize| f & mask != 0;
    Some([(b(0x1), b(0x2000)), (b(0x20), b(0x40)), (b(0x2), b(0x4)), (b(0x8), b(0x10))])
}

#[cfg(target_os = "windows")]
fn held_sides() -> Option<[(bool, bool); 4]> {
    #[link(name = "user32")]
    extern "system" {
        fn GetKeyState(vk: i32) -> i16;
    }
    let d = |vk: i32| unsafe { GetKeyState(vk) } < 0;
    // VK_LCONTROL/RCONTROL, VK_LMENU/RMENU, VK_LSHIFT/RSHIFT, VK_LWIN/RWIN.
    Some([(d(0xA2), d(0xA3)), (d(0xA4), d(0xA5)), (d(0xA0), d(0xA1)), (d(0x5B), d(0x5C))])
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn held_sides() -> Option<[(bool, bool); 4]> {
    None
}
