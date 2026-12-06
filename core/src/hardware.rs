use crate::device::{self, Deck};
use crate::host::Host;
use crate::host::context;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Open {
    deck: Box<dyn Deck>,
    prev: Vec<bool>,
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
        let img = host.render_cfg(profile.key(page, i), &context(page, i), size);
        d.deck.set_key_image(i, &img)?;
    }
    d.deck.flush()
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
                    let mut o = Open { prev: vec![false; i.keys], deck, drawn: 0 };
                    if let Err(e) = redraw(&host, &mut o) {
                        eprintln!("initial draw failed: {e:#}");
                        continue;
                    }
                    open.insert(id, o);
                }
            }
            host.set_devices(
                open.values()
                    .map(|o| {
                        let i = o.deck.info();
                        if i.name.starts_with(i.vendor) { i.name.clone() } else { format!("{} {}", i.vendor, i.name) }
                    })
                    .collect(),
            );
        }

        let mut dead = vec![];
        for (id, o) in open.iter_mut() {
            match o.deck.read_keys(20) {
                Ok(Some(states)) => {
                    for (i, down) in states.iter().enumerate() {
                        let was = o.prev.get(i).copied().unwrap_or(false);
                        if *down && !was {
                            host.press(i);
                        } else if !*down && was {
                            host.release(i);
                        }
                    }
                    o.prev = states;
                }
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
