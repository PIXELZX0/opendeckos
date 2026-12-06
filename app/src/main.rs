//! OpenDeckOS desktop app (GPUI): drives attached decks, shows a virtual deck,
//! and serves the web remote used by iPhone/iPad (GPUI has no iOS target).
use gpui::{prelude::*, *};
use opendeck_core::{hardware, server, Host, Profile};
use std::{path::PathBuf, sync::Arc, time::Duration};

struct DeckView {
    host: Arc<Host>,
    seen: u64,
    remote: String,
    editor_url: String,
}

impl Render for DeckView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.host.state();
        let mut grid = div().flex().flex_col().gap_3();
        for r in 0..s.rows {
            let mut row = div().flex().gap_3();
            for c in 0..s.cols {
                let i = r * s.cols + c;
                let key = s.keys.iter().find(|k| k.index == i);
                let mut b = div().id(("key", i)).size_24().rounded_xl().flex().items_center().justify_center();
                b = match key {
                    Some(k) => {
                        let host = self.host.clone();
                        b.bg(rgb(u32::from_be_bytes([0, k.color[0], k.color[1], k.color[2]])))
                            .text_color(rgb(0xffffff))
                            .cursor_pointer()
                            .active(|s| s.opacity(0.7))
                            .on_click(cx.listener(move |_, _, _, _| host.press(i)))
                            .child(k.label.clone())
                    }
                    None => b.bg(rgb(0x11141a)),
                };
                row = row.child(b);
            }
            grid = grid.child(row);
        }
        let devices = if s.devices.is_empty() { "No deck connected".to_string() } else { s.devices.join(", ") };
        div()
            .size_full()
            .bg(rgb(0x0e1015))
            .text_color(rgb(0xe8eaf0))
            .p_6()
            .flex()
            .flex_col()
            .gap_4()
            .child(div().text_sm().text_color(rgb(0x8a90a0)).child(format!("{} · {}", s.page_name, devices)))
            .child(grid)
            .child(
                div()
                    .id("open-editor")
                    .px_4()
                    .py_2()
                    .w_40()
                    .rounded_lg()
                    .bg(rgb(0x2f6df0))
                    .text_color(rgb(0xffffff))
                    .cursor_pointer()
                    .child("Edit profile…")
                    .on_click(cx.listener(|this, _, _, _| {
                        let _ = open::that(&this.editor_url);
                    })),
            )
            .child(div().text_xs().text_color(rgb(0x8a90a0)).child(self.remote.clone()))
    }
}

fn main() {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let dir = home.join(".opendeckos");
    let _ = std::fs::create_dir_all(&dir);
    let profile = Profile::load_or_create(&dir.join("profile.json")).expect("profile");
    let token = std::fs::read_to_string(dir.join("token")).ok().map(|t| t.trim().to_string()).filter(|t| t.len() >= 16).unwrap_or_else(|| {
        let t = server::new_token();
        let _ = std::fs::write(dir.join("token"), &t);
        t
    });
    let host = Arc::new(Host::new(profile, token.clone()).with_path(dir.join("profile.json")));

    // Web remote for iPhone/iPad. Loopback unless OPENDECK_LAN=1.
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let ip = if std::env::var("OPENDECK_LAN").is_ok_and(|v| v == "1") { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
    // Prefer the well-known port so iPhone/iPad keep their saved address; fall back to any free port.
    let bound = match rt.block_on(server::serve(host.clone(), (ip, 7878).into())) {
        Ok(a) => Some(a),
        Err(_) => rt.block_on(server::serve(host.clone(), (ip, 0).into())).ok(),
    };
    let editor_url = bound.map(|a| format!("http://127.0.0.1:{}/editor?token={}", a.port(), token)).unwrap_or_default();
    let remote = match bound {
        Some(a) => format!("Remote: port {} · token {} {}", a.port(), token, if ip[0] == 0 { "" } else { "(loopback only; OPENDECK_LAN=1 for iPhone/iPad)" }),
        None => "Remote server unavailable".into(),
    };
    let h = host.clone();
    std::thread::spawn(move || hardware::run(h));

    Application::new().run(move |cx: &mut App| {
        let (host, editor_url, remote) = (host.clone(), editor_url.clone(), remote.clone());
        cx.open_window(WindowOptions::default(), |_, cx| {
            cx.new(|cx| {
                // Repaint when hardware/remote presses change the page or devices.
                cx.spawn(async move |this: WeakEntity<DeckView>, cx: &mut AsyncApp| loop {
                    cx.background_executor().timer(Duration::from_millis(100)).await;
                    if this
                        .update(cx, |v, cx| {
                            let now = v.host.version.load(std::sync::atomic::Ordering::SeqCst);
                            if now != v.seen {
                                v.seen = now;
                                cx.notify();
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                })
                .detach();
                DeckView { host, seen: 0, remote, editor_url }
            })
        })
        .expect("window");
        cx.activate(true);
    });
    drop(rt);
}
