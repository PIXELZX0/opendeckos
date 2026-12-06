//! Headless OpenDeckOS host: drives attached decks and serves the remote UI.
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
        println!("{:<10} {:<28} {:<6} driver", "VID:PID", "product", "iface");
        for d in api.device_list() {
            let driver = if device::elgato::model(d.vendor_id(), d.product_id()).is_some() {
                "elgato"
            } else if device::mirabox::model(d.vendor_id(), d.product_id()).is_some() {
                "mirabox (known ID, experimental)"
            } else {
                "-"
            };
            println!(
                "{:04x}:{:04x}  {:<28} {:<6} {}  [{}]",
                d.vendor_id(), d.product_id(),
                d.product_string().unwrap_or("?"),
                d.interface_number(), driver,
                d.manufacturer_string().unwrap_or("?")
            );
        }
        Ok(())
    }

    fn open_raw(id: &str) -> Result<hidapi::HidDevice> {
        let (v, p) = parse_id(id)?;
        let api = hidapi::HidApi::new()?;
        api.open(v, p).with_context(|| format!("cannot open {id} (permissions? on Linux add a udev rule; on macOS grant Input Monitoring)"))
    }

    /// Print raw input reports so the key->byte mapping can be verified.
    pub fn probe(id: &str) -> Result<()> {
        let dev = open_raw(id)?;
        // Some models only report keys after the wake command.
        let _ = dev.write(&device::mirabox::command(b"DIS", &[]));
        println!("Press keys on the device (Ctrl+C to quit). Raw input reports:");
        let mut buf = [0u8; 512];
        loop {
            let n = match dev.read_timeout(&mut buf, 500) {
                Ok(n) => n,
                Err(e) => {
                    eprintln!("read error: {e} ({e:?})");
                    return Err(e.into());
                }
            };
            if n > 0 {
                let hex: Vec<String> = buf[..n].iter().map(|b| format!("{b:02x}")).collect();
                println!("[{n:3}] {}", hex.join(" "));
            }
        }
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
  --test-pattern VID:PID            paint every key with its number";
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    // Reject typos (e.g. `list-hid`) instead of silently starting the daemon.
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--lan" | "--list-hid" => {}
            "--port" | "--profile" | "--install-plugin" | "--probe" | "--strip-test" | "--size" | "--test-pattern" => {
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
    println!("OpenDeckOS host on port {}  (open http://127.0.0.1:{}/ )", bound.port(), bound.port());
    println!("pairing token: {token}\nprofile editor: http://127.0.0.1:{}/editor?token={token}", bound.port());
    if !lan {
        println!("loopback only; use --lan to allow iPhone/iPad on your network");
    }
    let pport = opendeck_core::plugins::start(host.clone(), dir.clone()).await?;
    println!("Stream Deck plugins: {} loaded (SDK port {pport}, folder {})", host.catalog().plugins.len(), opendeck_core::plugins::plugins_dir(&dir).display());
    let h = host.clone();
    std::thread::spawn(move || hardware::run(h));
    tokio::signal::ctrl_c().await?;
    Ok(())
}
