//! Headless OpenDeck OS host: drives attached decks and serves the remote UI.
use opendeck_core::{hardware, server, Host, Profile};
use std::path::PathBuf;
use std::sync::Arc;

fn arg_val(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

mod tools {
    use anyhow::{bail, Context, Result};
    use opendeck_core::device;
    use opendeck_core::profile::{Action, KeyCfg};
    use opendeck_core::render;

    fn parse_id(s: &str) -> Result<(u16, u16)> {
        let (v, p) = s.split_once(':').context("expected VID:PID, e.g. 5548:6670")?;
        Ok((u16::from_str_radix(v.trim_start_matches("0x"), 16)?, u16::from_str_radix(p.trim_start_matches("0x"), 16)?))
    }

    pub fn list_hid() -> Result<()> {
        let api = hidapi::HidApi::new()?;
        println!("{:<10} {:<28} {:<6} {:<10} driver", "VID:PID", "product", "iface", "usage");
        for d in api.device_list() {
            let driver = if device::elgato::model(d.vendor_id(), d.product_id()).is_some() {
                "elgato"
            } else if device::mirabox::model(d.vendor_id(), d.product_id()).is_some() {
                "mirabox/ajazz (experimental)"
            } else if device::au05::matches(d.vendor_id(), d.product_id(), device::usage(d).0) {
                "ulanzi au05 (experimental)"
            } else if device::ulanzi::matches(d.vendor_id(), d.product_id(), d.interface_number(), device::usage(d).0) {
                "ulanzi (experimental)"
            } else {
                "-"
            };
            println!(
                "{:04x}:{:04x}  {:<28} {:<6} {:04x}:{:04x}  {}  [{}]",
                d.vendor_id(), d.product_id(),
                d.product_string().unwrap_or("?"),
                d.interface_number(), device::usage(d).0, device::usage(d).1, driver,
                d.manufacturer_string().unwrap_or("?")
            );
        }
        Ok(())
    }

    /// Print raw input reports from every HID interface of the device, tagged with its usage page:usage.
    pub fn probe(id: &str) -> Result<()> {
        let (v, p) = parse_id(id)?;
        let api = hidapi::HidApi::new()?;
        let mut threads = vec![];
        for info in api.device_list().filter(|d| d.vendor_id() == v && d.product_id() == p) {
            let tag = format!("{:04x}:{:04x}", device::usage(info).0, device::usage(info).1);
            let dev = match info.open_device(&api) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("{tag}: cannot open ({e}); on macOS grant Input Monitoring, on Linux add a udev rule");
                    continue;
                }
            };
            // Some Mirabox models only report keys after the wake command.
            if let Some(m) = device::mirabox::model(v, p) {
                let _ = dev.write(&device::mirabox::command(b"DIS", &[], m.packet()));
            }
            let au05 = device::au05::matches(v, p, device::usage(info).0);
            if au05 {
                for r in device::au05::init() {
                    println!("{tag}: AU05 init -> {:?}", dev.write(&r));
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            threads.push(std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                let mut beat = std::time::Instant::now();
                loop {
                    if au05 && beat.elapsed() > std::time::Duration::from_secs(1) {
                        beat = std::time::Instant::now();
                        let _ = dev.write(&device::au05::heartbeat());
                    }
                    match dev.read_timeout(&mut buf, 500) {
                        Ok(0) => {}
                        Ok(n) => {
                            let plain = if au05 { device::au05::decode(&buf[..n]) } else { None };
                            let shown = plain.as_deref().unwrap_or(&buf[..n]);
                            let hex: Vec<String> = shown.iter().map(|b| format!("{b:02x}")).collect();
                            println!("{tag} [{n:3}] {}", hex.join(" "));
                        }
                        Err(e) => return eprintln!("{tag}: read error: {e}"),
                    }
                }
            }));
        }
        if threads.is_empty() {
            bail!("no openable interface for {id}; see --list-hid");
        }
        println!("Press keys on the device (Ctrl+C to quit). Raw input reports:");
        for t in threads {
            let _ = t.join();
        }
        Ok(())
    }

    /// Send numbered images to hardware slots 15..=17 (the 6th column / side strip) to learn what they are.
    pub fn strip_test(id: &str, size: u32) -> Result<()> {
        let (v, p) = parse_id(id)?;
        let api = hidapi::HidApi::new()?;
        let info = api.device_list().find(|d| d.vendor_id() == v && d.product_id() == p).context("device not found")?;
        let Some(mut deck) = device::open(&api, info) else { bail!("no driver for {id}") };
        for (n, slot) in (15..18).enumerate() {
            let c = [[255, 0, 255], [0, 220, 220], [255, 140, 0]][n];
            let cfg = KeyCfg { index: slot, label: format!("S{}", slot), color: c, icon: None, action: Action::None };
            deck.set_raw_slot_image(slot, &render::render_key(Some(&cfg), size), size, 270)?;
            println!("sent {size}px image to slot {slot}");
        }
        deck.flush()?;
        println!("Look at the side strip: did anything change? (magenta S15, cyan S16, orange S17)");
        Ok(())
    }

    /// Paint every key with its number so orientation and key order can be checked by eye.
    pub fn test_pattern(id: &str) -> Result<()> {
        let (v, p) = parse_id(id)?;
        let api = hidapi::HidApi::new()?;
        let info = api.device_list().find(|d| d.vendor_id() == v && d.product_id() == p).context("device not found; see --list-hid")?;
        let Some(mut deck) = device::open(&api, info) else { bail!("no driver for {id}; add it to MODELS in core/src/device/mirabox.rs") };
        let (n, size) = (deck.info().keys, deck.info().image_size);
        println!("{} {}: {n} keys, {size}px images", deck.info().vendor, deck.info().name);
        deck.set_brightness(70)?;
        deck.clear()?;
        for i in 0..n {
            let c = [[200, 60, 60], [60, 160, 60], [60, 90, 200], [180, 140, 40]][i % 4];
            let cfg = KeyCfg { index: i, label: format!("{}", i + 1), color: c, icon: None, action: Action::None };
            deck.set_key_image(i, &render::render_key(Some(&cfg), size))?;
        }
        deck.flush()?;
        println!("Done. Keys should read 1..{n} left-to-right, top-to-bottom, upright. Report what you see.");
        Ok(())
    }
}

fn config_dir() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_default();
    home.join(".opendeckos")
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    const USAGE: &str = "opendeckd [--lan] [--port N] [--profile FILE]
  --lan                listen on all interfaces so iPhone/iPad can connect (token required)
  --install-plugin F   install a .streamDeckPlugin file or *.sdPlugin folder, then exit
diagnostics:
  --list-hid           list HID devices and which driver claims them
  --probe VID:PID      print raw input reports (verify key mapping)
  --strip-test VID:PID [--size N]   send test images to side-strip slots 15..=17
  --test-pattern VID:PID            paint every key with its number
  --send-hotkey KEYS   send a shortcut after 1 s, e.g. \"cmd+shift+4\" (checks permissions)";
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    // Reject typos (e.g. `list-hid`) instead of silently starting the daemon.
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--lan" | "--list-hid" => {}
            "--port" | "--profile" | "--install-plugin" | "--probe" | "--strip-test" | "--size" | "--test-pattern" | "--send-hotkey" => {
                it.next();
            }
            _ => anyhow::bail!("unknown argument `{a}`\n{USAGE}"),
        }
    }
    if args.iter().any(|a| a == "--list-hid") {
        return tools::list_hid();
    }
    if let Some(id) = arg_val(&args, "--probe") {
        return tools::probe(&id);
    }
    if let Some(id) = arg_val(&args, "--strip-test") {
        return tools::strip_test(&id, arg_val(&args, "--size").and_then(|v| v.parse().ok()).unwrap_or(85));
    }
    if let Some(id) = arg_val(&args, "--test-pattern") {
        return tools::test_pattern(&id);
    }
    if let Some(k) = arg_val(&args, "--send-hotkey") {
        let hk = opendeck_core::hotkey::parse(&k).map_err(anyhow::Error::msg)?;
        std::thread::sleep(std::time::Duration::from_secs(1));
        opendeck_core::hotkey::send(&hk)?;
        std::thread::sleep(std::time::Duration::from_secs(1));
        println!("sent {k}");
        return Ok(());
    }
    if let Some(f) = arg_val(&args, "--install-plugin") {
        let dst = opendeck_core::plugins::install(std::path::Path::new(&f), &opendeck_core::plugins::plugins_dir(&config_dir()))?;
        println!("installed {}", dst.display());
        return Ok(());
    }
    let lan = args.iter().any(|a| a == "--lan");
    let port: u16 = arg_val(&args, "--port").and_then(|p| p.parse().ok()).unwrap_or(7878);
    let dir = config_dir();
    let ppath = arg_val(&args, "--profile").map(PathBuf::from).unwrap_or(dir.join("profile.json"));
    let profile = Profile::load_or_create(&ppath)?;

    // Persist the pairing token so remote devices stay paired across restarts.
    let tpath = dir.join("token");
    let token = match std::fs::read_to_string(&tpath) {
        Ok(t) if t.trim().len() >= 16 => t.trim().to_string(),
        _ => {
            let t = server::new_token();
            std::fs::create_dir_all(&dir)?;
            std::fs::write(&tpath, &t)?;
            t
        }
    };

    let host = Arc::new(Host::new(profile, token.clone()).with_path(ppath));
    let ip = if lan { [0, 0, 0, 0] } else { [127, 0, 0, 1] };
    let bound = server::serve(host.clone(), (ip, port).into()).await?;
    println!("OpenDeck OS host on port {}  (open http://127.0.0.1:{}/ )", bound.port(), bound.port());
    println!("pairing token: {token}\nprofile editor: http://127.0.0.1:{}/editor?token={token}", bound.port());
    if !lan {
        println!("loopback only; use --lan to allow iPhone/iPad on your network");
    }
    let pport = opendeck_core::plugins::start(host.clone(), dir.clone()).await?;
    println!("Stream Deck plugins: {} loaded (SDK port {pport}, folder {})", host.catalog().plugins.len(), opendeck_core::plugins::plugins_dir(&dir).display());
    let h = host.clone();
    std::thread::spawn(move || hardware::run(h));
    let h = host.clone();
    std::thread::spawn(move || opendeck_core::focus::watch(h));
    tokio::signal::ctrl_c().await?;
    Ok(())
}
