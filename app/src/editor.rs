//! Native profile editor: pages, key grid (with side strip), key inspector and global search.
use crate::text_input::TextInput;
use gpui::{prelude::*, *};
use opendeck_core::edit::{describe, hex_color, parse_hex_color};
use opendeck_core::profile::{Action, KeyCfg, Profile};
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
    sel: Option<usize>,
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
        self.sync_inputs(cx);
        cx.notify();
    }

    fn select_key(&mut self, page: usize, key: Option<usize>, cx: &mut Context<Self>) {
        self.page = page.min(self.draft.pages.len().saturating_sub(1));
        self.sel = key;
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

    fn create_key(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.sel {
            let key = KeyCfg { index: i, label: String::new(), color: [32, 36, 48], icon: None, action: Action::None };
            self.draft.set_key(self.page, key);
            self.sync_inputs(cx);
            cx.notify();
        }
    }

    fn delete_key(&mut self, cx: &mut Context<Self>) {
        if let Some(i) = self.sel {
            self.draft.remove_key(self.page, i);
            self.sync_inputs(cx);
            cx.notify();
        }
    }

    fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let text = self.value.read(cx).text().to_string();
        let target = (self.page + 1) % self.draft.pages.len().max(1);
        if let Some(k) = self.key_mut() {
            let keep_page = if let Action::Page { page } = k.action { page } else { target };
            k.action = kind.build(&text, keep_page);
        }
        cx.notify();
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
        let n = (self.draft.strip as isize + delta).clamp(0, 8) as usize;
        self.draft.strip = n;
        if let Some(s) = self.sel {
            if s >= self.draft.slots() {
                self.sel = None;
                self.sync_inputs(cx);
            }
        }
        cx.notify();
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

    fn key_cell(&self, i: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let key = self.draft.key(self.page, i);
        let selected = self.sel == Some(i);
        let page = self.page;
        let mut d = div()
            .id(("cell", i))
            .size(px(CELL))
            .rounded_lg()
            .flex()
            .items_center()
            .justify_center()
            .px_1()
            .text_sm()
            .overflow_hidden()
            .cursor_pointer()
            .border_2()
            .border_color(if selected { rgb(0xffffff) } else { rgba(0x00000000) })
            .on_click(cx.listener(move |this, _, _, cx| this.select_key(page, Some(i), cx)));
        d = match key {
            Some(k) => d
                .bg(rgb(rgb_of(k.color)))
                .text_color(if luma(k.color) > 140.0 { rgb(0x000000) } else { rgb(0xffffff) })
                .child(k.label.replace('\n', " ")),
            None => d.bg(rgb(0x11141a)).text_color(rgb(MUTED)).child("+"),
        };
        d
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
                            Some(k) => this.select_key(page, Some(k), cx),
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
        let grid_keys = cols * rows;
        let mut grid = div().flex().flex_col().gap_2();
        for r in 0..rows {
            let mut row = div().flex().gap_2();
            for c in 0..cols {
                row = row.child(self.key_cell(r * cols + c, cx));
            }
            grid = grid.child(row);
        }
        let mut strip_col = div().flex().flex_col().gap_2().ml_4().pl_4().border_l_1().border_color(rgb(LINE));
        for n in 0..strip {
            strip_col = strip_col.child(self.key_cell(grid_keys + n, cx));
        }
        div()
            .id("center")
            .flex_1()
            .h_full()
            .p_5()
            .flex()
            .flex_col()
            .gap_4()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(div().text_sm().text_color(rgb(MUTED)).child("Page name"))
                    .child(div().w(px(260.)).child(self.page_name.clone())),
            )
            .child(div().flex().child(grid).when(strip > 0, |d| d.child(strip_col)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child(format!("Side strip keys: {}", strip))
                    .child(button("strip-", "−", false).on_click(cx.listener(|this, _, _, cx| this.change_strip(-1, cx))))
                    .child(button("strip+", "+", false).on_click(cx.listener(|this, _, _, cx| this.change_strip(1, cx))))
                    .child("(Mirabox HSV293S: 3)"),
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
        let title = if sel >= grid_keys { format!("Strip key {}", sel - grid_keys + 1) } else { format!("Key {}", sel + 1) };
        panel = panel.child(div().text_lg().child(title));

        let Some(key) = self.selected().cloned() else {
            return panel
                .child(div().text_sm().text_color(rgb(MUTED)).child("This key is empty."))
                .child(button("create", "+ Create key", true).on_click(cx.listener(|this, _, _, cx| this.create_key(cx))));
        };

        let caption = |t: &str| div().text_xs().text_color(rgb(MUTED)).child(t.to_string());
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
                    .border_color(if key.color == col { rgb(0xffffff) } else { rgb(LINE) })
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_color(col, cx))),
            );
        }
        panel = panel.child(sw).child(self.hex.clone()).child(caption("ICON IMAGE")).child(self.icon.clone()).child(caption("ACTION"));

        let kind = Kind::of(&key.action);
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
        if let Action::Page { page: target } = key.action {
            let mut pg = div().flex().flex_wrap().gap_2();
            for (i, p) in self.draft.pages.iter().enumerate() {
                pg = pg.child(button(("target", i), p.name.clone(), i == target).on_click(cx.listener(move |this, _, _, cx| this.set_target_page(i, cx))));
            }
            panel = panel.child(pg);
        }
        panel
            .child(div().text_xs().text_color(rgb(MUTED)).child(describe(&key.action, &self.draft.pages)))
            .child(button("del-key", "Delete key", false).text_color(rgb(DANGER)).on_click(cx.listener(|this, _, _, cx| this.delete_key(cx))))
    }
}

impl Render for Editor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dirty = self.dirty();
        let state = self.host.state();
        let devices = if state.devices.is_empty() { "No deck connected".to_string() } else { state.devices.join(", ") };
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
