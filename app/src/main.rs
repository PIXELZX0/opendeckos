#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! OpenDeck OS desktop app (GPUI): drives attached decks, edits profiles natively,
//! and serves the web/SwiftUI remote used by iPhone/iPad (GPUI has no iOS target).
mod editor;
mod perms;
mod text_input;
#[cfg(target_os = "macos")]
mod tray;
#[cfg(windows)]
mod tray_win;
mod update;

use gpui::{prelude::*, *};
use opendeck_core::{hardware, plugins, server, Host, Profile};
use std::{path::PathBuf, sync::Arc};

fn main() {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    let dir = home.join(".opendeckos");
    let _ = std::fs::create_dir_all(&dir);
    let ppath = dir.join("profile.json");
    let profile = Profile::load_or_create(&ppath).expect("profile");
    let token = std::fs::read_to_string(dir.join("token")).ok().map(|t| t.trim().to_string()).filter(|t| t.len() >= 16).unwrap_or_else(|| {
        let t = server::new_token();
        let _ = std::fs::write(dir.join("token"), &t);
        t
    });
    let host = Arc::new(Host::new(profile, token.clone()).with_path(ppath));

    // Remote for iPhone/iPad. Loopback unless OPENDECK_LAN=1; prefer 7878 so saved addresses keep working.
    let rt = tokio::runtime::Runtime::new().expect("tokio");
    let lan = std::env::var("OPENDECK_LAN").is_ok_and(|v| v == "1");
    let ip = if lan { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
    let bound = match rt.block_on(server::serve(host.clone(), (ip, 7878).into())) {
        Ok(a) => Some(a),
        Err(_) => rt.block_on(server::serve(host.clone(), (ip, 0).into())).ok(),
    };
    let remote = match bound {
        Some(a) => format!(
            "Pairing · port {} · token {}{}",
            a.port(),
            token,
            if lan { "" } else { " · loopback only (set OPENDECK_LAN=1 for iPhone/iPad)" }
        ),
        None => "Remote server unavailable".into(),
    };
    let web = bound.map(|a| format!("http://127.0.0.1:{}", a.port()));
    if let Err(e) = rt.block_on(plugins::start(host.clone(), dir.clone())) {
        eprintln!("Stream Deck plugins unavailable: {e:#}");
    }
    let plugins_dir = plugins::plugins_dir(&dir);
    let h = host.clone();
    std::thread::spawn(move || hardware::run(h));
    let h = host.clone();
    std::thread::spawn(move || opendeck_core::focus::watch(h));
    opendeck_core::discord::load(&dir);
    let h = host.clone();
    std::thread::spawn(move || opendeck_core::discord::run(h));

    Application::new().run(move |cx: &mut App| {
        text_input::bind_keys(cx);
        #[cfg(target_os = "macos")]
        set_dock_icon();
        #[cfg(target_os = "macos")]
        tray::install();
        let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
        let (host, remote, web, plugins_dir) = (host.clone(), remote.clone(), web.clone(), plugins_dir.clone());
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions { title: Some("OpenDeck OS".into()), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| {
                // macOS: closing the window only hides it; the decks keep working from the menu bar.
                #[cfg(target_os = "macos")]
                window.on_window_should_close(cx, |_, _| {
                    if let Some(mtm) = objc2::MainThreadMarker::new() {
                        tray::hide(mtm);
                    }
                    false
                });
                // Windows: same, with a notification-area icon.
                #[cfg(windows)]
                {
                    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                    if let Ok(RawWindowHandle::Win32(h)) = window.window_handle().map(|h| h.as_raw()) {
                        tray_win::install(h.hwnd.get() as _);
                        window.on_window_should_close(cx, |_, _| {
                            tray_win::hide();
                            false
                        });
                    }
                }
                #[cfg(not(any(target_os = "macos", windows)))]
                let _ = window;
                cx.new(|cx| editor::Editor::new(host, remote, web, plugins_dir, cx))
            },
        )
        .expect("window");
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
    drop(rt);
}

/// Show the OpenDeck OS icon in the Dock even when not run from the .app bundle.
#[cfg(target_os = "macos")]
fn set_dock_icon() {
    use objc2::{AllocAnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    let Some(mtm) = MainThreadMarker::new() else { return };
    let data = NSData::with_bytes(include_bytes!("../assets/icon.png"));
    if let Some(img) = NSImage::initWithData(NSImage::alloc(), &data) {
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&img)) };
    }
}
