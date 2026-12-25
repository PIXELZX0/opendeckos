use crate::device::{self, Deck, Input};
use crate::host::Host;
use crate::render;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Open {
    deck: Box<dyn Deck>,
    prev: Vec<bool>,
    prev_dials: Vec<bool>,
    drawn: u64,
}

fn redraw(host: &Host, d: &mut Open) -> anyhow::Result<()> {
    let profile = host.profile();
    let page = host.page();
    d.drawn = host.version.load(Ordering::SeqCst);
    d.deck.set_brightness(profile.brightness)?;
    let (n, size, grid) = (d.deck.info().keys, d.deck.info().image_size, d.deck.info().grid_keys);
    for i in 0..n {
        // Leave the factory strip picture alone until the profile uses the strip.
        if i >= grid && profile.strip == 0 && profile.key(page, i).is_none() {
            continue;
        }
        let img = render::render_key(profile.key(page, i), size);
        d.deck.set_key_image(i, &img)?;
    }
    if let Some((w, h)) = d.deck.info().touch {
        let dials: Vec<_> = (0..d.deck.info().dials).map(|i| profile.dial(page, i)).collect();
        d.deck.set_touch_image(&render::render_touch(&dials, w, h))?;
    }
    if let Some((w, h)) = d.deck.info().screen {
        let name = profile.pages.get(page).map(|p| p.name.as_str()).unwrap_or_default();
        d.deck.set_screen_image(&render::render_banner(name, w, h))?;
    }
    d.deck.flush()
}

/// Indices that went from released to pressed.
fn pressed<'a>(prev: &'a [bool], now: &'a [bool]) -> impl Iterator<Item = usize> + 'a {
    now.iter().enumerate().filter(|(i, down)| **down && !prev.get(*i).copied().unwrap_or(false)).map(|(i, _)| i)
}

fn handle(host: &Host, d: &mut Open, input: Input) {
    // Horizontal travel (px) before a drag counts as a page swipe.
    const SWIPE: i32 = 100;
    match input {
        Input::Keys(now) => {
            let info = d.deck.info();
            let (grid, neo) = (info.grid_keys, info.screen.is_some());
            for i in pressed(&d.prev, &now) {
                // Unassigned Neo touch points page back and forth, as in the vendor app.
                if neo && i >= grid && host.profile().key(host.page(), i).is_none() {
                    host.step_page(if i == grid { -1 } else { 1 });
                } else {
                    host.press(i);
                }
            }
            d.prev = now;
        }
        Input::DialPress(now) => {
            pressed(&d.prev_dials, &now).for_each(|i| host.press_dial(i));
            d.prev_dials = now;
        }
        Input::DialTurn(ticks) => {
            for (i, t) in ticks.into_iter().enumerate().filter(|(_, t)| *t != 0) {
                host.turn_dial(i, t);
            }
        }
        Input::Tap { x } => {
            if let (Some((w, _)), dials @ 1..) = (d.deck.info().touch, d.deck.info().dials) {
                host.press_dial((x as usize * dials / w as usize).min(dials - 1));
            }
        }
        // Swipe left shows the next page, like a phone.
        Input::Swipe { from_x, to_x } => match to_x as i32 - from_x as i32 {
            dx if dx <= -SWIPE => host.step_page(1),
            dx if dx >= SWIPE => host.step_page(-1),
            _ => {}
        },
    }
}

/// Blocking loop: discovers decks (hot-plug), forwards presses, redraws on change.
pub fn run(host: Arc<Host>) {
    let mut api = match hidapi::HidApi::new() {
        Ok(a) => a,
        Err(e) => return eprintln!("HID unavailable: {e}"),
    };
    let mut open: HashMap<String, Open> = HashMap::new();
    let mut last_scan = Instant::now() - Duration::from_secs(60);
    loop {
        if last_scan.elapsed() > Duration::from_secs(2) {
            last_scan = Instant::now();
            let _ = api.refresh_devices();
            for info in api.device_list() {
                let id = info.path().to_string_lossy().into_owned();
                if open.contains_key(&id) {
                    continue;
                }
                if let Some(deck) = device::open(&api, info) {
                    let i = deck.info();
                    eprintln!("connected: {} {}{}", i.vendor, i.name, if i.experimental { " (experimental)" } else { "" });
                    let mut o = Open { prev: vec![false; i.keys], prev_dials: vec![false; i.dials], deck, drawn: 0 };
                    if let Err(e) = redraw(&host, &mut o) {
                        eprintln!("initial draw failed: {e:#}");
                        continue;
                    }
                    open.insert(id, o);
                }
            }
            host.set_devices(open.values().map(|o| format!("{} {}", o.deck.info().vendor, o.deck.info().name)).collect());
        }

        let mut dead = vec![];
        for (id, o) in open.iter_mut() {
            match o.deck.read_input(20) {
                Ok(Some(input)) => handle(&host, o, input),
                Ok(None) => {}
                Err(_) => dead.push(id.clone()),
            }
            if o.drawn != host.version.load(Ordering::SeqCst) && redraw(&host, o).is_err() {
                dead.push(id.clone());
            }
        }
        for id in dead {
            open.remove(&id);
            eprintln!("device disconnected");
            last_scan = Instant::now() - Duration::from_secs(60);
        }
        if open.is_empty() {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
