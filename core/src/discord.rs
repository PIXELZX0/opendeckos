//! Discord Rich Presence: Discord shows "Playing OpenDeck OS" on the user's profile while the app runs.
//! Talks to the local Discord client over its IPC socket/pipe; does nothing while Discord isn't running.
use crate::Host;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Application ID from discord.com/developers/applications; its name is the "game" Discord shows.
/// `OPENDECK_DISCORD_CLIENT_ID` at run or build time overrides the project's own app.
pub fn client_id() -> Option<String> {
    std::env::var("OPENDECK_DISCORD_CLIENT_ID")
        .ok()
        .or_else(|| option_env!("OPENDECK_DISCORD_CLIENT_ID").map(Into::into))
        .or_else(|| Some("1579507312937140284".into()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
}

/// What Discord shows under "Playing OpenDeck OS".
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// No presence at all.
    Off,
    /// Only "Playing OpenDeck OS" and the time.
    Plain,
    /// The shown profile's name.
    #[default]
    Profile,
    /// "Profile · Page".
    Page,
    /// `Presence::text`.
    Custom,
}

impl Status {
    pub const ALL: [Status; 5] = [Status::Off, Status::Plain, Status::Profile, Status::Page, Status::Custom];
}

/// The user's choice, saved in `discord.json` next to the profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Presence {
    #[serde(default)]
    pub status: Status,
    #[serde(default)]
    pub text: String,
}

static SETTINGS: Mutex<Presence> = Mutex::new(Presence { status: Status::Profile, text: String::new() });
static FILE: OnceLock<PathBuf> = OnceLock::new();

pub fn presence() -> Presence {
    SETTINGS.lock().unwrap().clone()
}

/// Change what is shown; Discord updates within a couple of seconds.
pub fn set_presence(p: Presence) {
    let mut cur = SETTINGS.lock().unwrap();
    if *cur == p {
        return;
    }
    *cur = p;
    if let Some(f) = FILE.get() {
        if let Err(e) = serde_json::to_string_pretty(&*cur).map_err(io::Error::from).and_then(|t| std::fs::write(f, t)) {
            eprintln!("saving {}: {e}", f.display());
        }
    }
}

/// Read the saved choice from `dir/discord.json`; later changes are saved there. Call once at startup.
pub fn load(dir: &Path) {
    let f = dir.join("discord.json");
    if let Some(p) = std::fs::read_to_string(&f).ok().and_then(|t| serde_json::from_str(&t).ok()) {
        *SETTINGS.lock().unwrap() = p;
    }
    let _ = FILE.set(f);
}

/// Keep the presence up for the life of the process, reconnecting when Discord restarts. Blocks: run on a thread.
pub fn run(host: Arc<Host>) {
    let Some(id) = client_id() else { return };
    let start = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let want = || activity(&presence(), &host, start);
    loop {
        if want().is_some() {
            if let Some(mut s) = connect() {
                if let Err(e) = session(&mut s, &id, TICK, want) {
                    eprintln!("discord presence: {e:#}");
                }
            }
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}

const TICK: Duration = Duration::from_secs(2);

/// The activity to show, or None when presence is off. Status text comes from the first connected deck.
fn activity(p: &Presence, host: &Host, start: u64) -> Option<Value> {
    let dev = host.devices().into_iter().next().unwrap_or_default();
    let prof = host.profile(&dev);
    let details = match p.status {
        Status::Off => return None,
        Status::Plain => String::new(),
        Status::Profile => prof.name.clone(),
        Status::Page => match prof.pages.get(host.page(&dev)) {
            Some(pg) => format!("{} · {}", prof.name, pg.name),
            None => prof.name.clone(),
        },
        Status::Custom => p.text.trim().to_string(),
    };
    let mut a = json!({
        "timestamps": { "start": start },
        // Shown only if an art asset named "logo" was uploaded to the Discord application.
        "assets": { "large_image": "logo", "large_text": "OpenDeck OS" },
    });
    // Discord rejects details shorter than 2 or longer than 128 characters.
    let details: String = details.chars().take(128).collect();
    if details.chars().count() >= 2 {
        a["details"] = details.into();
    }
    Some(a)
}

/// A Discord connection that can tell, without blocking, whether a read would return something (data or EOF).
trait Ipc: Read + Write {
    fn ready(&self) -> io::Result<bool>;
}

#[cfg(unix)]
impl Ipc for std::os::unix::net::UnixStream {
    fn ready(&self) -> io::Result<bool> {
        use std::os::fd::AsRawFd;
        let mut p = libc::pollfd { fd: self.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd, zero timeout.
        match unsafe { libc::poll(&mut p, 1, 0) } {
            n if n < 0 => Err(io::Error::last_os_error()),
            n => Ok(n > 0), // POLLIN, POLLHUP or POLLERR: the next read returns data, EOF or the error
        }
    }
}

#[cfg(windows)]
impl Ipc for std::fs::File {
    fn ready(&self) -> io::Result<bool> {
        use std::os::windows::io::AsRawHandle;
        let mut avail = 0u32;
        // SAFETY: valid pipe handle; no buffer is read, only the byte count.
        let ok = unsafe { windows_sys::Win32::System::Pipes::PeekNamedPipe(self.as_raw_handle() as _, std::ptr::null_mut(), 0, std::ptr::null_mut(), &mut avail, std::ptr::null_mut()) };
        if ok == 0 {
            return Err(io::Error::last_os_error()); // pipe closed: Discord quit
        }
        Ok(avail > 0)
    }
}

// ponytail: only the standard socket dirs; Flatpak/Snap Discord ($XDG_RUNTIME_DIR/app/com.discordapp.Discord) not searched.
#[cfg(unix)]
fn connect() -> Option<std::os::unix::net::UnixStream> {
    let dir = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().find_map(std::env::var_os).map_or("/tmp".into(), std::path::PathBuf::from);
    (0..10).find_map(|i| std::os::unix::net::UnixStream::connect(dir.join(format!("discord-ipc-{i}"))).ok())
}

#[cfg(windows)]
fn connect() -> Option<std::fs::File> {
    (0..10).find_map(|i| std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{i}")).ok())
}

/// Handshake, then keep the activity in step with `want` and answer pings. Returns Ok when `want` turns
/// presence off (closing the connection clears it), Err when Discord goes away.
fn session<S: Ipc>(s: &mut S, id: &str, tick: Duration, want: impl Fn() -> Option<Value>) -> anyhow::Result<()> {
    send(s, 0, &json!({ "v": 1, "client_id": id }))?;
    let (op, ready) = recv(s)?;
    anyhow::ensure!(op == 1, "handshake refused: {ready}");
    let mut shown = None;
    loop {
        let Some(a) = want() else { return Ok(()) };
        if shown.as_ref() != Some(&a) {
            send(s, 1, &json!({ "cmd": "SET_ACTIVITY", "nonce": "1", "args": { "pid": std::process::id(), "activity": a } }))?;
            shown = Some(a);
        }
        while s.ready()? {
            match recv(s)? {
                (2, v) => anyhow::bail!("closed by Discord: {v}"),
                (3, v) => send(s, 4, &v)?,
                (_, v) if v["evt"] == "ERROR" => eprintln!("discord presence: {}", v["data"]["message"]),
                _ => {}
            }
        }
        std::thread::sleep(tick);
    }
}

/// One frame: opcode and length (little-endian u32) then JSON, written at once (Windows pipes want whole frames).
fn send(s: &mut impl Write, op: u32, v: &Value) -> io::Result<()> {
    let body = v.to_string();
    let mut f = Vec::with_capacity(8 + body.len());
    f.extend(op.to_le_bytes());
    f.extend((body.len() as u32).to_le_bytes());
    f.extend(body.as_bytes());
    s.write_all(&f)?;
    s.flush()
}

fn recv(s: &mut impl Read) -> io::Result<(u32, Value)> {
    let mut h = [0u8; 8];
    s.read_exact(&mut h)?;
    let op = u32::from_le_bytes([h[0], h[1], h[2], h[3]]);
    let len = u32::from_le_bytes([h[4], h[5], h[6], h[7]]) as usize;
    if len > 1 << 20 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut b = vec![0; len];
    s.read_exact(&mut b)?;
    Ok((op, serde_json::from_slice(&b).unwrap_or(Value::Null)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// Fake Discord: replies are queued up front, what we send is collected.
    struct Fake {
        input: io::Cursor<Vec<u8>>,
        out: Vec<u8>,
    }
    impl Read for Fake {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            self.input.read(b)
        }
    }
    impl Write for Fake {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.out.write(b)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    impl Ipc for Fake {
        fn ready(&self) -> io::Result<bool> {
            Ok((self.input.position() as usize) < self.input.get_ref().len())
        }
    }
    fn fake(replies: &[(u32, Value)]) -> Fake {
        let mut input = vec![];
        for (op, v) in replies {
            send(&mut input, *op, v).unwrap();
        }
        Fake { input: io::Cursor::new(input), out: vec![] }
    }

    #[test]
    fn updates_only_on_change_pongs_and_stops_when_off() {
        let mut f = fake(&[(1, json!({ "evt": "READY" })), (3, json!({ "p": 7 }))]);
        // Same activity twice, a new one, then presence turned off.
        let wants = [Some(json!({ "details": "A" })), Some(json!({ "details": "A" })), Some(json!({ "details": "B" })), None];
        let n = Cell::new(0);
        session(&mut f, "123", Duration::ZERO, || {
            n.set(n.get() + 1);
            wants[n.get() - 1].clone()
        })
        .unwrap();
        let mut sent = io::Cursor::new(f.out);
        let (op, hello) = recv(&mut sent).unwrap();
        assert_eq!((op, hello["client_id"].as_str()), (0, Some("123")));
        let (op, a) = recv(&mut sent).unwrap();
        assert_eq!((op, &a["args"]["activity"]["details"]), (1, &json!("A")));
        assert_eq!(recv(&mut sent).unwrap(), (4, json!({ "p": 7 })));
        let (_, b) = recv(&mut sent).unwrap();
        assert_eq!(b["args"]["activity"]["details"], "B");
        assert!(recv(&mut sent).is_err(), "nothing else sent");
    }

    #[test]
    fn refused_handshake() {
        let mut f = fake(&[(2, json!({ "code": 4000, "message": "Invalid Client ID" }))]);
        assert!(session(&mut f, "1", Duration::ZERO, || Some(json!({}))).unwrap_err().to_string().contains("Invalid Client ID"));
    }

    #[test]
    fn status_text() {
        let host = Host::new(crate::Profile::default(), "t".repeat(16));
        let d = |status, text: &str| activity(&Presence { status, text: text.into() }, &host, 0).map(|a| a["details"].clone());
        assert_eq!(d(Status::Off, ""), None);
        assert_eq!(d(Status::Plain, ""), Some(Value::Null));
        assert_eq!(d(Status::Profile, ""), Some(json!("Default")));
        assert_eq!(d(Status::Page, ""), Some(json!("Default · Home")));
        assert_eq!(d(Status::Custom, " Ranked grind "), Some(json!("Ranked grind")));
        assert_eq!(d(Status::Custom, "x"), Some(Value::Null)); // too short for Discord
        assert_eq!(d(Status::Custom, &"y".repeat(200)).unwrap().as_str().unwrap().len(), 128);
    }
}
