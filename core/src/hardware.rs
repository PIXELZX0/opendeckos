use crate::device::{self, Deck};
use image::{imageops, RgbImage};
use crate::host::Host;
use crate::host::{context, Layout, LogoWrite};
use crate::profile::{Action, KeyCfg};
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

struct Open {
    /// Profile name in the host (see `deck_id`).
    dev: String,
    deck: Box<dyn Deck>,
    prev: Vec<bool>,
    drawn: u64,
    /// Last picture sent per key and to the LCD strip (`usize::MAX`), on decks with a strip: turning a
    /// dial changes little, so only that is encoded and sent again.
    sent: HashMap<usize, RgbImage>,
}

/// True if `img` is new for `slot`, and remembers it.
fn fresh(sent: &mut HashMap<usize, RgbImage>, slot: usize, img: &RgbImage) -> bool {
    let new = sent.get(&slot) != Some(img);
    if new {
        sent.insert(slot, img.clone());
    }
    new
}

fn redraw(host: &Host, d: &mut Open) -> anyhow::Result<()> {
    let profile = host.profile(&d.dev);
    let page = host.page(&d.dev);
    d.drawn = host.version.load(Ordering::SeqCst);
    d.deck.set_brightness(profile.brightness)?;
    let (n, size, grid) = (d.deck.info().keys, d.deck.info().image_size, d.deck.info().grid_keys);
    for i in 0..n {
        // Leave the factory strip picture alone until the profile uses the strip.
        if i >= grid && profile.strip == 0 && profile.key(page, i).is_none() {
            continue;
        }
        let img = host.render_cfg(profile.key(page, i), &context(&d.dev, page, i), size);
        if d.deck.touch_size().is_none() || fresh(&mut d.sent, i, &img) {
            d.deck.set_key_image(i, &img)?;
        }
    }
    // Each dial's part of the LCD strip shows its dial action, or else what pushing the dial does.
    if let Some((w, h)) = d.deck.touch_size() {
        let dials = d.deck.info().dials;
        let first = n - dials * 3;
        let mut strip = RgbImage::new(w, h);
        for dial in 0..dials {
            let i = first + dial * 3 + 1;
            let seg = w / dials as u32;
            let face = host.render_strip(profile.key(page, i), &context(&d.dev, page, i), seg, h);
            imageops::replace(&mut strip, &face, (dial as u32 * seg) as i64, 0);
        }
        if fresh(&mut d.sent, usize::MAX, &strip) {
            d.deck.set_touch_image(&strip)?;
        }
    }
    if let Some((w, h)) = d.deck.screen_size() {
        let name = profile.pages.get(page).map(|p| p.name.clone()).unwrap_or_default();
        let cfg = KeyCfg { index: 0, label: name, color: [0, 0, 0], icon: None, action: Action::None };
        let mut screen = RgbImage::new(w, h);
        imageops::replace(&mut screen, &host.render_cfg(Some(&cfg), "", h), (w.saturating_sub(h) / 2) as i64, 0);
        d.deck.set_screen_image(&screen)?;
    }
    d.deck.flush()
}

/// EXPERIMENTAL: the profile's wallpaper becomes the deck's boot logo (fills the gaps between keys).
fn write_logo(host: &Host, o: &mut Open) {
    host.set_logo_state(&o.dev, LogoWrite::Writing);
    let r = match host.wallpaper_canvas(&o.dev, o.deck.info().image_size) {
        Some(img) if o.deck.info().lcd.is_some() => o.deck.set_logo(&img.to_rgb8()).map_err(|e| format!("{e:#}")),
        Some(_) => Err("this deck has no full-screen background".into()),
        None => Err("choose a wallpaper first".into()),
    };
    eprintln!("boot logo write on {}: {:?}", o.dev, r);
    host.set_logo_state(&o.dev, LogoWrite::Done(r));
    o.drawn = 0; // keys again on top
    host.bump();
}

/// Name a deck's profile is stored under: its model, e.g. "Mirabox HSV293S".
/// ponytail: two decks of the same model share one profile; add a serial number if that matters.
pub fn deck_id(i: &device::DeviceInfo) -> String {
    if i.name.starts_with(i.vendor) { i.name.clone() } else { format!("{} {}", i.vendor, i.name) }
}

/// Blocking loop: discovers decks (hot-plug), forwards presses, redraws on change.
pub fn run(host: Arc<Host>) {
    let mut api = match hidapi::HidApi::new() {
        Ok(a) => a,
        Err(e) => return eprintln!("HID unavailable: {e}"),
    };
    let levels = host.clone();
    std::thread::spawn(move || crate::levels::watch(levels));
    let media = host.clone();
    std::thread::spawn(move || crate::media::watch(media));
    let mut open: HashMap<String, Open> = HashMap::new();
    let mut last_scan = Instant::now() - Duration::from_secs(60);
    let mut minute = crate::clock::now().minute;
    loop {
        // Clock keys: redraw when the minute turns.
        let m = crate::clock::now().minute;
        if m != minute {
            minute = m;
            host.bump();
        }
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
                    let dev = deck_id(i);
                    host.add_device(&dev, Layout { cols: i.cols, rows: i.rows, strip: i.keys - i.grid_keys, dials: i.dials, lcd: i.lcd });
                    let mut o = Open { dev, prev: vec![false; i.keys], deck, drawn: 0, sent: HashMap::new() };
                    if let Err(e) = redraw(&host, &mut o) {
                        eprintln!("initial draw failed: {e:#}");
                        continue;
                    }
                    open.insert(id, o);
                }
            }
            let mut names: Vec<String> = open.values().map(|o| o.dev.clone()).collect();
            names.sort();
            names.dedup();
            host.set_devices(names);
        }

        let mut dead = vec![];
        for (id, o) in open.iter_mut() {
            // Every report waiting in the queue, not one per pass: a quick tap is a down and an
            // up report back to back, and both must be seen in order.
            let mut timeout = 20;
            for _ in 0..64 {
                match o.deck.read_keys(timeout) {
                    Ok(Some(states)) => {
                        for (i, down) in states.iter().enumerate() {
                            let was = o.prev.get(i).copied().unwrap_or(false);
                            if *down && !was {
                                match o.deck.page_keys().and_then(|k| k.iter().position(|k| *k == i)) {
                                    Some(side) if host.profile(&o.dev).key(host.page(&o.dev), i).is_none() => {
                                        host.step_page(&o.dev, if side == 0 { -1 } else { 1 });
                                    }
                                    _ => host.press(&o.dev, i),
                                }
                            } else if !*down && was {
                                host.release(&o.dev, i);
                            }
                        }
                        o.prev = states;
                        timeout = 0;
                    }
                    Ok(None) => break,
                    Err(_) => {
                        dead.push(id.clone());
                        break;
                    }
                }
            }
            if let Some(delta) = o.deck.take_swipe() {
                host.step_page(&o.dev, delta);
            }
            host.set_battery(&o.dev, o.deck.battery());
            if host.logo_state(&o.dev) == Some(LogoWrite::Pending) {
                write_logo(&host, o);
            }
            if o.drawn != host.version.load(Ordering::SeqCst) && redraw(&host, o).is_err() {
                dead.push(id.clone());
            }
        }
        for id in dead {
            if let Some(o) = open.remove(&id) {
                host.release_all(&o.dev);
                host.set_battery(&o.dev, None);
            }
            eprintln!("device disconnected");
            last_scan = Instant::now() - Duration::from_secs(60);
        }
        if open.is_empty() {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
