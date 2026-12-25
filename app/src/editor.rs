//! Native profile editor: pages, keys, LCD segments, dials, inspector and global search.
use crate::text_input::TextInput;
use gpui::{prelude::*, *};
use opendeck_core::edit::{describe, hex_color, parse_hex_color, PRESETS};
use opendeck_core::profile::{Action, DialCfg, KeyCfg, Profile};
use opendeck_core::Host;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

const BG: u32 = 0x0e1015;
const PANEL: u32 = 0x141821;
const LINE: u32 = 0x232a38;
const FG: u32 = 0xe8eaf0;
const MUTED: u32 = 0x8a90a0;
const ACCENT: u32 = 0x2f6df0;
const CARD: u32 = 0x161a22;
const DANGER: u32 = 0xc84632;
const OK: u32 = 0x3cb371;
const CELL: f32 = 88.0;

const PALETTE: [u32; 10] = [0x1e5ac8, 0xc84632, 0x28963c, 0x5a3ca0, 0xc89614, 0x20242f, 0x0e8c8c, 0xb43c78, 0x6e6e78, 0x000000];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    None,
    Url,
    Hotkey,
    Run,
    Page,
    Next,
    Prev,
}

const KINDS: [(Kind, &str); 7] = [
    (Kind::None, "None"),
    (Kind::Url, "Open URL"),
    (Kind::Hotkey, "Hotkey"),
    (Kind::Run, "Run command"),
    (Kind::Page, "Go to page"),
    (Kind::Next, "Next page"),
    (Kind::Prev, "Prev page"),
];

impl Kind {
    fn of(a: &Action) -> Kind {
        match a {
            Action::None => Kind::None,
            Action::OpenUrl { .. } => Kind::Url,
            Action::Hotkey { .. } => Kind::Hotkey,
            Action::Run { .. } => Kind::Run,
            Action::Page { .. } => Kind::Page,
            Action::NextPage => Kind::Next,
            Action::PrevPage => Kind::Prev,
        }
    }

    fn has_text(self) -> bool {
        matches!(self, Kind::Url | Kind::Hotkey | Kind::Run)
    }

    fn build(self, text: &str, page: usize) -> Action {
        match self {
            Kind::None => Action::None,
            Kind::Url => Action::OpenUrl { url: text.into() },
            Kind::Hotkey => Action::Hotkey { keys: text.into() },
            Kind::Run => Action::Run { command: text.into() },
            Kind::Page => Action::Page { page },
            Kind::Next => Action::NextPage,
            Kind::Prev => Action::PrevPage,
        }
    }
}

fn action_text(a: &Action) -> String {
    match a {
        Action::OpenUrl { url } => url.clone(),
        Action::Hotkey { keys } => keys.clone(),
        Action::Run { command } => command.clone(),
        _ => String::new(),
    }
}

/// What the inspector is editing: a key position, or one of a dial's three actions.
#[derive(Clone, Copy, PartialEq)]
enum Sel {
    Key(usize),
    Dial(usize, Slot),
}

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Press,
    Left,
    Right,
}

const SLOTS: [(Slot, &str); 3] = [(Slot::Press, "Push / LCD tap"), (Slot::Left, "Turn left"), (Slot::Right, "Turn right")];

/// Keys and dials share label, colour, icon and action editing.
struct Item<'a> {
    label: &'a mut String,
    color: &'a mut [u8; 3],
    icon: &'a mut Option<String>,
    action: &'a mut Action,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Button,
    /// Segment of the side LCD strip.
    Segment,
    /// Neo touch point.
    Touch,
}

fn luma(c: [u8; 3]) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

fn rgb_of(c: [u8; 3]) -> u32 {
    u32::from_be_bytes([0, c[0], c[1], c[2]])
}

fn button(id: impl Into<ElementId>, text: impl Into<SharedString>, active: bool) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(if active { ACCENT } else { CARD }))
        .border_1()
        .border_color(rgb(if active { ACCENT } else { LINE }))
        .text_sm()
        .cursor_pointer()
        .hover(|s| s.opacity(0.85))
        .child(text.into())
}

pub struct Editor {
    host: Arc<Host>,
    /// Last profile known to be live on the host; `draft` is the user's working copy.
    base: Profile,
    draft: Profile,
    page: usize,
    sel: Option<Sel>,
    remotes: usize,
    status: Option<(String, bool)>,
    seen: u64,
    remote: String,
    search: Entity<TextInput>,
    page_name: Entity<TextInput>,
    label: Entity<TextInput>,
    icon: Entity<TextInput>,
    value: Entity<TextInput>,
    hex: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

impl Editor {
    pub fn new(host: Arc<Host>, remote: String, cx: &mut Context<Self>) -> Self {
        let mk = |cx: &mut Context<Self>, ph: &str| cx.new(|cx| TextInput::new(cx, ph));
        let search = mk(cx, "Search pages, labels, actions…");
        let page_name = mk(cx, "Page name");
        let label = mk(cx, "Label (use \\n for a new line)");
        let icon = mk(cx, "Image path (optional)");
        let value = mk(cx, "");
        let hex = mk(cx, "#rrggbb");
        let subs = vec![
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.observe(&page_name, |this, _, cx| this.on_page_name(cx)),
            cx.observe(&label, |this, _, cx| this.on_label(cx)),
            cx.observe(&icon, |this, _, cx| this.on_icon(cx)),
            cx.observe(&value, |this, _, cx| this.on_value(cx)),
            cx.observe(&hex, |this, _, cx| this.on_hex(cx)),
        ];
        let draft = host.profile();
        let mut ed = Editor {
            host,
            base: draft.clone(),
            draft,
            page: 0,
            sel: None,
            remotes: 0,
            status: None,
            seen: 0,
            remote,
            search,
            page_name,
            label,
            icon,
            value,
            hex,
            _subs: subs,
        };
        ed.sync_inputs(cx);

        // Follow changes made elsewhere (hardware presses, web editor) while we have no unsaved edits.
        cx.spawn(async move |this: WeakEntity<Editor>, cx: &mut AsyncApp| loop {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            if this
                .update(cx, |ed, cx| {
                    let remotes = ed.host.remotes.load(Ordering::SeqCst);
                    if remotes != ed.remotes {
                        ed.remotes = remotes;
                        cx.notify();
                    }
                    let now = ed.host.version.load(Ordering::SeqCst);
                    if now != ed.seen {
                        ed.seen = now;
                        let live = ed.host.profile();
                        if live != ed.base {
                            if ed.draft == ed.base {
                                // No local edits: follow the change (e.g. made in the web editor).
                                ed.draft = live.clone();
                                ed.page = ed.page.min(ed.draft.pages.len().saturating_sub(1));
                                ed.sel = None;
                                ed.sync_inputs(cx);
                            } else {
                                ed.status = Some(("Profile changed elsewhere; saving will overwrite it".into(), true));
                            }
                            ed.base = live;
                        }
                        cx.notify();
                    }
                })
                .is_err()
            {
                break;
            }
        })
        .detach();
        ed
    }

    // ---- state helpers -------------------------------------------------------------------

    fn dirty(&self) -> bool {
        self.draft != self.base
    }

    /// The selected key or dial, if it has been created.
    fn item_mut(&mut self) -> Option<Item<'_>> {
        let sel = self.sel?;
        let page = self.draft.pages.get_mut(self.page)?;
        Some(match sel {
            Sel::Key(i) => {
                let k = page.keys.iter_mut().find(|k| k.index == i)?;
                Item { label: &mut k.label, color: &mut k.color, icon: &mut k.icon, action: &mut k.action }
            }
            Sel::Dial(i, slot) => {
                let d = page.dials.iter_mut().find(|d| d.index == i)?;
                let action = match slot {
                    Slot::Press => &mut d.press,
                    Slot::Left => &mut d.left,
                    Slot::Right => &mut d.right,
                };
                Item { label: &mut d.label, color: &mut d.color, icon: &mut d.icon, action }
            }
        })
    }

    /// Copy of the selected item: (label, colour, icon, action).
    fn selected(&self) -> Option<(String, [u8; 3], Option<String>, Action)> {
        match self.sel? {
            Sel::Key(i) => self.draft.key(self.page, i).map(|k| (k.label.clone(), k.color, k.icon.clone(), k.action.clone())),
            Sel::Dial(i, slot) => self.draft.dial(self.page, i).map(|d| {
                let action = match slot {
                    Slot::Press => &d.press,
                    Slot::Left => &d.left,
                    Slot::Right => &d.right,
                };
                (d.label.clone(), d.color, d.icon.clone(), action.clone())
            }),
        }
    }

    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let name = self.draft.pages.get(self.page).map(|p| p.name.clone()).unwrap_or_default();
        self.page_name.update(cx, |i, cx| i.set_text(&name, cx));
        let (label, icon, value, hex) = match self.selected() {
            Some((label, color, icon, action)) => (label.replace('\n', "\\n"), icon.unwrap_or_default(), action_text(&action), hex_color(color)),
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
        self.sync_inputs(cx);
        cx.notify();
    }

    fn select_item(&mut self, page: usize, sel: Option<Sel>, cx: &mut Context<Self>) {
        self.page = page.min(self.draft.pages.len().saturating_sub(1));
        self.sel = sel;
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

    fn on_label(&mut self, cx: &mut Context<Self>) {
        let t = self.label.read(cx).text().replace("\\n", "\n");
        if let Some(it) = self.item_mut() {
            if *it.label != t {
                *it.label = t;
                cx.notify();
            }
        }
    }

    fn on_icon(&mut self, cx: &mut Context<Self>) {
        let t = self.icon.read(cx).text().trim().to_string();
        let v = if t.is_empty() { None } else { Some(t) };
        if let Some(it) = self.item_mut() {
            if *it.icon != v {
                *it.icon = v;
                cx.notify();
            }
        }
    }

    fn on_value(&mut self, cx: &mut Context<Self>) {
        let t = self.value.read(cx).text().to_string();
        if let Some(it) = self.item_mut() {
            let kind = Kind::of(it.action);
            if kind.has_text() && action_text(it.action) != t {
                *it.action = kind.build(&t, 0);
                cx.notify();
            }
        }
    }

    fn on_hex(&mut self, cx: &mut Context<Self>) {
        let Some(c) = parse_hex_color(self.hex.read(cx).text()) else { return };
        if let Some(it) = self.item_mut() {
            if *it.color != c {
                *it.color = c;
                cx.notify();
            }
        }
    }

    // ---- commands --------------------------------------------------------------------------

    fn create_item(&mut self, cx: &mut Context<Self>) {
        let (label, color) = (String::new(), [32, 36, 48]);
        match self.sel {
            Some(Sel::Key(index)) => self.draft.set_key(self.page, KeyCfg { index, label, color, icon: None, action: Action::None }),
            Some(Sel::Dial(index, _)) => self.draft.set_dial(
                self.page,
                DialCfg { index, label, color, icon: None, press: Action::None, left: Action::None, right: Action::None },
            ),
            None => return,
        }
        self.sync_inputs(cx);
        cx.notify();
    }

    fn delete_item(&mut self, cx: &mut Context<Self>) {
        match self.sel {
            Some(Sel::Key(i)) => self.draft.remove_key(self.page, i),
            Some(Sel::Dial(i, _)) => self.draft.remove_dial(self.page, i),
            None => return,
        }
        self.sync_inputs(cx);
        cx.notify();
    }

    fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let text = self.value.read(cx).text().to_string();
        let target = (self.page + 1) % self.draft.pages.len().max(1);
        if let Some(it) = self.item_mut() {
            let keep_page = if let Action::Page { page } = *it.action { page } else { target };
            *it.action = kind.build(&text, keep_page);
        }
        cx.notify();
    }

    fn set_color(&mut self, c: [u8; 3], cx: &mut Context<Self>) {
        if let Some(it) = self.item_mut() {
            *it.color = c;
        }
        self.hex.update(cx, |i, cx| i.set_text(&hex_color(c), cx));
        cx.notify();
    }

    fn set_target_page(&mut self, p: usize, cx: &mut Context<Self>) {
        if let Some(it) = self.item_mut() {
            *it.action = Action::Page { page: p };
        }
        cx.notify();
    }

    /// Drop a selection that the current layout no longer shows.
    fn trim_selection(&mut self, cx: &mut Context<Self>) {
        let gone = match self.sel {
            Some(Sel::Key(i)) => i >= self.draft.slots(),
            Some(Sel::Dial(i, _)) => i >= self.draft.dials,
            None => false,
        };
        if gone {
            self.sel = None;
            self.sync_inputs(cx);
        }
        cx.notify();
    }

    fn set_preset(&mut self, n: usize, cx: &mut Context<Self>) {
        self.draft.apply_preset(&PRESETS[n]);
        self.trim_selection(cx);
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
        self.draft.strip = (self.draft.strip as isize + delta).clamp(0, 8) as usize;
        self.trim_selection(cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.status = Some(match self.host.set_profile(self.draft.clone()) {
            Ok(()) => {
                self.base = self.draft.clone();
                ("Saved — deck updated".to_string(), false)
            }
            Err(e) => (e, true),
        });
        cx.notify();
    }

    fn revert(&mut self, cx: &mut Context<Self>) {
        self.base = self.host.profile();
        self.draft = self.base.clone();
        self.page = self.page.min(self.draft.pages.len().saturating_sub(1));
        self.sel = None;
        self.sync_inputs(cx);
        self.status = None;
        cx.notify();
    }

    // ---- rendering -------------------------------------------------------------------------

    fn key_cell(&self, i: usize, shape: Shape, cx: &mut Context<Self>) -> impl IntoElement {
        let key = self.draft.key(self.page, i);
        let selected = self.sel == Some(Sel::Key(i));
        let page = self.page;
        let (w, h) = match shape {
            Shape::Button => (CELL, CELL),
            Shape::Segment => (CELL, 54.),
            Shape::Touch => (46., 46.),
        };
        let mut d = div()
            .id(("cell", i))
            .w(px(w))
            .h(px(h))
            .flex()
            .items_center()
            .justify_center()
            .px_1()
            .text_sm()
            .overflow_hidden()
            .cursor_pointer()
            .border_2()
            .border_color(if selected { rgb(0xffffff) } else if shape == Shape::Button { rgba(0x00000000) } else { rgb(0x3a4154) })
            .on_click(cx.listener(move |this, _, _, cx| this.select_item(page, Some(Sel::Key(i)), cx)));
        d = match shape {
            Shape::Button => d.rounded_lg(),
            Shape::Segment => d.rounded_sm(),
            Shape::Touch => d.rounded_full(),
        };
        match key {
            Some(k) => d
                .bg(rgb(rgb_of(k.color)))
                .text_color(if luma(k.color) > 140.0 { rgb(0x000000) } else { rgb(0xffffff) })
                .child(k.label.replace('\n', " ")),
            None => d.bg(rgb(if shape == Shape::Button { 0x11141a } else { 0x000000 })).text_color(rgb(MUTED)).child("+"),
        }
    }

    /// One dial as an LCD segment (`knob` false) or as the round knob itself.
    fn dial_cell(&self, i: usize, knob: bool, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let dial = self.draft.dial(self.page, i);
        let selected = matches!(self.sel, Some(Sel::Dial(d, _)) if d == i);
        let page = self.page;
        let color = dial.map(|d| d.color);
        let label = dial.map(|d| d.label.replace('\n', " ")).unwrap_or_default();
        let d = div()
            .id((if knob { "knob" } else { "lcd" }, i))
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .cursor_pointer()
            .text_xs()
            .text_color(rgb(if color.is_some_and(|c| luma(c) > 140.0) { 0x000000 } else { 0xffffff }))
            .bg(rgb(color.map(rgb_of).unwrap_or(if knob { CARD } else { 0x000000 })))
            .on_click(cx.listener(move |this, _, _, cx| this.select_item(page, Some(Sel::Dial(i, Slot::Press)), cx)));
        if knob {
            let size = width.min(64.);
            div().w(px(width)).flex().justify_center().child(
                d.size(px(size))
                    .rounded_full()
                    .border_4()
                    .border_color(rgb(if selected { 0xffffff } else { 0x3a4154 }))
                    .child(format!("D{}", i + 1)),
            )
        } else {
            div().child(
                d.w(px(width))
                    .h(px(52.))
                    .rounded_sm()
                    .border_2()
                    .border_color(rgb(if selected { 0xffffff } else { 0x232a38 }))
                    .child(if label.is_empty() { format!("LCD {}", i + 1) } else { label }),
            )
        }
    }

    fn left_column(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).text().to_string();
        let hits = self.draft.search(&query);
        let mut col = div()
            .id("left")
            .w(px(270.))
            .flex_none()
            .h_full()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(LINE))
            .p_3()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll()
            .child(self.search.clone());

        if !query.trim().is_empty() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} result(s)", hits.len())));
            for (n, h) in hits.into_iter().enumerate() {
                let (page, key) = (h.page, h.key);
                col = col.child(
                    div()
                        .id(("hit", n))
                        .p_2()
                        .rounded_md()
                        .bg(rgb(CARD))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x1d2330)))
                        .on_click(cx.listener(move |this, _, _, cx| match key {
                            Some(k) => this.select_item(page, Some(Sel::Key(k)), cx),
                            None => this.select_page(page, cx),
                        }))
                        .child(div().text_sm().child(h.title))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(h.detail)),
                );
            }
            return col;
        }

        col = col.child(div().text_xs().text_color(rgb(MUTED)).child("PAGES"));
        for (i, p) in self.draft.pages.iter().enumerate() {
            let active = i == self.page;
            col = col.child(
                div()
                    .id(("page", i))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .bg(rgb(if active { ACCENT } else { CARD }))
                    .cursor_pointer()
                    .flex()
                    .justify_between()
                    .on_click(cx.listener(move |this, _, _, cx| this.select_page(i, cx)))
                    .child(div().text_sm().child(p.name.clone()))
                    .child(div().text_xs().opacity(0.7).child(format!("{} keys", p.keys.len()))),
            );
        }
        col.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(button("add-page", "+ Page", false).on_click(cx.listener(|this, _, _, cx| this.add_page(cx))))
                .child(button("del-page", "Delete", false).on_click(cx.listener(|this, _, _, cx| this.delete_page(cx))))
                .child(button("pg-up", "↑", false).on_click(cx.listener(|this, _, _, cx| this.move_page(-1, cx))))
                .child(button("pg-dn", "↓", false).on_click(cx.listener(|this, _, _, cx| this.move_page(1, cx)))),
        )
        .child(
            button("show-dev", "Show this page on device", false).on_click(cx.listener(|this, _, _, cx| {
                this.host.set_page(this.page);
                this.status = Some(("Page shown on device (save first to include edits)".into(), false));
                cx.notify();
            })),
        )
    }

    fn center(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let (cols, rows, strip) = (self.draft.cols, self.draft.rows, self.draft.strip);
        let (touch, dials, lcd) = (self.draft.strip_touch, self.draft.dials, self.draft.lcd);
        let grid_keys = cols * rows;
        let mut grid = div().flex().flex_col().gap_2();
        for r in 0..rows {
            let mut row = div().flex().gap_2();
            for c in 0..cols {
                row = row.child(self.key_cell(r * cols + c, Shape::Button, cx));
            }
            grid = grid.child(row);
        }
        let grid_width = cols as f32 * (CELL + 8.) - 8.;
        if touch && strip > 0 {
            let mut points = div().flex().justify_between().w(px(grid_width));
            for n in 0..strip {
                points = points.child(self.key_cell(grid_keys + n, Shape::Touch, cx));
            }
            grid = grid.child(points);
        }
        if dials > 0 {
            let width = grid_width / dials as f32 - 4.;
            if lcd {
                let mut screen = div().flex().gap_1().p_1().rounded_md().bg(rgb(0x000000)).border_2().border_color(rgb(0x3a4154));
                for i in 0..dials {
                    screen = screen.child(self.dial_cell(i, false, width - 4., cx));
                }
                grid = grid.child(screen);
            }
            let mut knobs = div().flex().gap_1();
            for i in 0..dials {
                knobs = knobs.child(self.dial_cell(i, true, width, cx));
            }
            grid = grid.child(knobs);
        }
        let side = strip > 0 && !touch;
        let mut strip_col = div().flex().flex_col().gap_2().ml_4().p_2().rounded_md().bg(rgb(0x000000)).border_2().border_color(rgb(0x3a4154));
        if side {
            for n in 0..strip {
                strip_col = strip_col.child(self.key_cell(grid_keys + n, Shape::Segment, cx));
            }
        }
        let mut presets = div().flex().flex_wrap().items_center().gap_2().child(div().text_sm().text_color(rgb(MUTED)).child("Device"));
        for (n, p) in PRESETS.iter().enumerate() {
            let active = (p.cols, p.rows, p.strip, p.strip_touch, p.dials, p.lcd) == (cols, rows, strip, touch, dials, lcd);
            presets = presets.child(button(("preset", n), p.name, active).on_click(cx.listener(move |this, _, _, cx| this.set_preset(n, cx))));
        }
        div()
            .id("center")
            .flex_1()
            .h_full()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .overflow_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().text_color(rgb(MUTED)).child("Page name"))
                    .child(div().w(px(260.)).child(self.page_name.clone())),
            )
            .child(presets)
            .child(div().flex().items_start().child(grid).when(side, |d| d.child(strip_col)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(format!("{}: {}", if touch { "Touch points" } else { "Side LCD keys" }, strip))
                    .child(button("strip-", "−", false).on_click(cx.listener(|this, _, _, cx| this.change_strip(-1, cx))))
                    .child(button("strip+", "+", false).on_click(cx.listener(|this, _, _, cx| this.change_strip(1, cx)))),
            )
    }

    fn inspector(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut panel = div()
            .id("right")
            .w(px(330.))
            .flex_none()
            .h_full()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(LINE))
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .overflow_y_scroll();

        let Some(sel) = self.sel else {
            return panel.child(div().text_sm().text_color(rgb(MUTED)).child("Select a key to edit it, or search to jump to one."));
        };
        let grid_keys = self.draft.cols * self.draft.rows;
        let title = match sel {
            Sel::Dial(i, _) => format!("Dial {}", i + 1),
            Sel::Key(i) if i < grid_keys => format!("Button {}", i + 1),
            Sel::Key(i) if self.draft.strip_touch => format!("Touch point {}", i - grid_keys + 1),
            Sel::Key(i) => format!("LCD key {}", i - grid_keys + 1),
        };
        panel = panel.child(div().text_lg().child(title));

        let Some((_, color, _, action)) = self.selected() else {
            return panel
                .child(div().text_sm().text_color(rgb(MUTED)).child("This position is empty."))
                .child(button("create", "+ Create", true).on_click(cx.listener(|this, _, _, cx| this.create_item(cx))));
        };

        let caption = |t: &str| div().text_xs().text_color(rgb(MUTED)).child(t.to_string());
        if let Sel::Dial(i, current) = sel {
            let page = self.page;
            let mut slots = div().flex().flex_wrap().gap_2();
            for (n, (slot, name)) in SLOTS.iter().enumerate() {
                let slot = *slot;
                slots = slots.child(
                    button(("slot", n), *name, slot == current)
                        .on_click(cx.listener(move |this, _, _, cx| this.select_item(page, Some(Sel::Dial(i, slot)), cx))),
                );
            }
            panel = panel.child(caption("GESTURE")).child(slots);
        }
        panel = panel.child(caption("LABEL")).child(self.label.clone()).child(caption("COLOR"));

        let mut sw = div().flex().flex_wrap().gap_2();
        for (n, c) in PALETTE.iter().enumerate() {
            let col = [(c >> 16) as u8, (c >> 8) as u8, *c as u8];
            sw = sw.child(
                div()
                    .id(("sw", n))
                    .size(px(26.))
                    .rounded_md()
                    .bg(rgb(*c))
                    .border_2()
                    .border_color(if color == col { rgb(0xffffff) } else { rgb(LINE) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_color(col, cx))),
            );
        }
        panel = panel.child(sw).child(self.hex.clone()).child(caption("ICON IMAGE")).child(self.icon.clone()).child(caption("ACTION"));

        let kind = Kind::of(&action);
        let mut chips = div().flex().flex_wrap().gap_2();
        for (n, (k, name)) in KINDS.iter().enumerate() {
            let k = *k;
            chips = chips.child(button(("kind", n), *name, kind == k).on_click(cx.listener(move |this, _, _, cx| this.set_kind(k, cx))));
        }
        panel = panel.child(chips);

        if kind.has_text() {
            let hint = match kind {
                Kind::Url => "https://… or mailto:…",
                Kind::Hotkey => "e.g. cmd+shift+4, ctrl+c, f5 (macOS/Windows)",
                _ => "shell command (runs on this PC)",
            };
            panel = panel.child(caption(hint)).child(self.value.clone());
        }
        if let Action::Page { page: target } = action {
            let mut pg = div().flex().flex_wrap().gap_2();
            for (i, p) in self.draft.pages.iter().enumerate() {
                pg = pg.child(button(("target", i), p.name.clone(), i == target).on_click(cx.listener(move |this, _, _, cx| this.set_target_page(i, cx))));
            }
            panel = panel.child(pg);
        }
        panel
            .child(div().text_xs().text_color(rgb(MUTED)).child(describe(&action, &self.draft.pages)))
            .child(button("del-item", "Delete", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_item(cx))))
    }
}

impl Render for Editor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = self.dirty();
        let state = self.host.state();
        // Remote decks are listed only while one is really connected.
        let mut connected = state.devices.clone();
        match self.host.remotes.load(Ordering::SeqCst) {
            0 => {}
            1 => connected.push("Remote Deck".into()),
            n => connected.push(format!("Remote Deck ×{n}")),
        }
        let devices = if connected.is_empty() { "No deck connected".to_string() } else { connected.join(", ") };
        let status = self.status.clone();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px_4()
            .py_3()
            .border_b_1()
            .border_color(rgb(LINE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(div().text_lg().child("OpenDeckOS"))
                    .child(div().text_sm().text_color(rgb(MUTED)).child(devices)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .when_some(status, |d, (msg, err)| d.child(div().text_sm().text_color(rgb(if err { DANGER } else { OK })).child(msg)))
                    .when(dirty, |d| d.child(div().text_sm().text_color(rgb(0xc89614)).child("Unsaved changes")))
                    .child(button("revert", "Revert", false).on_click(cx.listener(|this, _, _, cx| this.revert(cx))))
                    .child(button("save", "Save", dirty).on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
            );

        div()
            .size_full()
            .bg(rgb(BG))
            .text_color(rgb(FG))
            .flex()
            .flex_col()
            .child(header)
            .child(div().flex().flex_1().min_h_0().child(self.left_column(cx)).child(self.center(cx)).child(self.inspector(cx)))
            .child(div().px_4().py_1().border_t_1().border_color(rgb(LINE)).text_xs().text_color(rgb(MUTED)).child(self.remote.clone()))
    }
}
