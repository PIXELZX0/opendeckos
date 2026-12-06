//! Ulanzi AU05 Vibe Key (VID fff1, PID 00dd): 3 keys + 1 knob, no displays.
//!
//! Protocol (from captures and Ulanzi Studio's own encoder, for interoperability):
//! vendor interface usage page 0xfffc, report id 0x55, 64-byte messages encrypted with
//! TEA (32 rounds, little-endian words, 8-byte blocks, ECB; the last block is cut to fit
//! the 63-byte report). Without "hooks mode" the keypad types its stored shortcuts; with
//! hooks mode on (after the dongle handshake, and with a heartbeat every second) it
//! reports keys as `8b 10 <code> <1=down|0=up> <index>` instead.
//!
//! The TEA key is not shipped here: it is read from the user's own Ulanzi Studio install
//! (see `key()`), or given as `OPENDECK_AU05_KEY=<32 hex digits>`.
//!
//! Logical keys: 0..3 = keys left to right, then the knob as [turn left, press, turn right].
use super::{Deck, DeviceInfo};
use anyhow::Result;
use hidapi::HidDevice;
use image::RgbImage;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

pub const VID: u16 = 0xfff1;
pub const PID: u16 = 0x00dd;
const USAGE_PAGE: u16 = 0xfffc;
const REPORT_ID: u8 = 0x55;
/// What the right key turns an all-zero block into (seen on the wire): identifies the key
/// without revealing it.
const ZERO_BLOCK: [u8; 8] = [0x38, 0x90, 0xc4, 0x99, 0xa3, 0x60, 0xaa, 0xad];
pub type Key = [u32; 4];
const DELTA: u32 = 0x9e37_79b9;
const KEYS: usize = 6;

pub fn matches(vid: u16, pid: u16, usage_page: u16) -> bool {
    vid == VID && pid == PID && usage_page == USAGE_PAGE
}

fn tea_encrypt(k: &Key, b: &mut [u8]) {
    let (mut v0, mut v1) = (u32::from_le_bytes(b[..4].try_into().unwrap()), u32::from_le_bytes(b[4..8].try_into().unwrap()));
    let mut sum = 0u32;
    for _ in 0..32 {
        sum = sum.wrapping_add(DELTA);
        v0 = v0.wrapping_add((v1 << 4).wrapping_add(k[0]) ^ v1.wrapping_add(sum) ^ (v1 >> 5).wrapping_add(k[1]));
        v1 = v1.wrapping_add((v0 << 4).wrapping_add(k[2]) ^ v0.wrapping_add(sum) ^ (v0 >> 5).wrapping_add(k[3]));
    }
    b[..4].copy_from_slice(&v0.to_le_bytes());
    b[4..8].copy_from_slice(&v1.to_le_bytes());
}

fn tea_decrypt(k: &Key, b: &mut [u8]) {
    let (mut v0, mut v1) = (u32::from_le_bytes(b[..4].try_into().unwrap()), u32::from_le_bytes(b[4..8].try_into().unwrap()));
    let mut sum = DELTA.wrapping_mul(32);
    for _ in 0..32 {
        v1 = v1.wrapping_sub((v0 << 4).wrapping_add(k[2]) ^ v0.wrapping_add(sum) ^ (v0 >> 5).wrapping_add(k[3]));
        v0 = v0.wrapping_sub((v1 << 4).wrapping_add(k[0]) ^ v1.wrapping_add(sum) ^ (v1 >> 5).wrapping_add(k[1]));
        sum = sum.wrapping_sub(DELTA);
    }
    b[..4].copy_from_slice(&v0.to_le_bytes());
    b[4..8].copy_from_slice(&v1.to_le_bytes());
}

/// Plain message -> HID report: report id + first 63 bytes of the encrypted 64-byte message.
pub fn encode(k: &Key, msg: &[u8]) -> Vec<u8> {
    let mut m = [0u8; 64];
    m[..msg.len()].copy_from_slice(msg);
    m.chunks_mut(8).for_each(|b| tea_encrypt(k, b));
    let mut out = vec![REPORT_ID];
    out.extend_from_slice(&m[..63]);
    out
}

/// HID report -> plain message (whole blocks only).
pub fn decode(k: &Key, report: &[u8]) -> Option<Vec<u8>> {
    if report.first() != Some(&REPORT_ID) || report.len() < 9 {
        return None;
    }
    let mut m = report[1..].to_vec();
    m.truncate((m.len() / 8) * 8);
    m.chunks_mut(8).for_each(|b| tea_decrypt(k, b));
    Some(m)
}

/// Dongle handshake Ulanzi Studio sends first: `06 02 05 01 <n & 0xf> <n as u32 LE>`.
pub fn dongle_auth(k: &Key, n: u32) -> Vec<u8> {
    let b = n.to_le_bytes();
    encode(k, &[0x06, 0x02, 0x05, 0x01, (n & 0xf) as u8, b[0], b[1], b[2], b[3]])
}

/// Everything sent on connect: handshake, then hooks mode on.
pub fn init(k: &Key) -> Vec<Vec<u8>> {
    vec![dongle_auth(k, 0x5a17_c0de), encode(k, &[0x06, 0x03, 0x0a, 0x01]), heartbeat(k), hooks_mode(k, true)]
}

/// "Host app alive", sent about once a second while Ulanzi Studio runs.
pub fn heartbeat(k: &Key) -> Vec<u8> {
    encode(k, &[0x06, 0x01, 0x23, 0x00, 0x01])
}

pub fn hooks_mode(k: &Key, on: bool) -> Vec<u8> {
    encode(k, &[0x01, 0x0b, 0x89, 0x04, on as u8])
}

pub fn is_key(k: &Key) -> bool {
    let mut z = [0u8; 8];
    tea_encrypt(k, &mut z);
    z == ZERO_BLOCK
}

/// Find the key among the 16-byte windows of a binary (4-byte aligned, as the u32 array is).
pub fn find_key(bin: &[u8]) -> Option<Key> {
    (0..bin.len().saturating_sub(15)).step_by(4).map(|i| std::array::from_fn(|w| u32::from_le_bytes(bin[i + 4 * w..i + 4 * w + 4].try_into().unwrap()))).find(is_key)
}

fn parse_hex_key(s: &str) -> Option<Key> {
    let s = s.trim();
    if s.len() != 32 || !s.is_ascii() {
        return None;
    }
    let bytes: Vec<u8> = (0..16).map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()).collect::<Option<_>>()?;
    Some(std::array::from_fn(|w| u32::from_le_bytes(bytes[4 * w..4 * w + 4].try_into().unwrap())))
}

/// Ulanzi Studio libraries that may hold the key, most likely first.
fn studio_files() -> Vec<PathBuf> {
    let mut out = vec![];
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    for app in [PathBuf::from("/Applications/Ulanzi Studio.app"), home.join("Applications/Ulanzi Studio.app")] {
        out.push(app.join("Contents/Frameworks/Ulanzi_Studio.dylib"));
    }
    // Windows: look through Ulanzi folders for its DLLs (layout not verified).
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        let Some(root) = std::env::var_os(var).map(PathBuf::from) else { continue };
        for dir in std::fs::read_dir(&root).into_iter().flatten().flatten() {
            if dir.file_name().to_string_lossy().to_lowercase().contains("ulanzi") {
                collect_dlls(&dir.path(), 3, &mut out);
            }
        }
    }
    out
}

fn collect_dlls(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && depth > 0 {
            collect_dlls(&p, depth - 1, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dll")) && e.metadata().is_ok_and(|m| m.len() < 64 << 20) {
            out.push(p);
        }
    }
}

/// The TEA key, looked up when an AU05 connects: `OPENDECK_AU05_KEY`, else found in the
/// installed Ulanzi Studio. Every candidate is checked against `ZERO_BLOCK`. A found key is
/// kept; a miss is retried on the next connect (e.g. after Studio gets installed).
pub fn key() -> Option<Key> {
    static FOUND: OnceLock<Key> = OnceLock::new();
    static WARNED: AtomicBool = AtomicBool::new(false);
    if let Some(k) = FOUND.get() {
        return Some(*k);
    }
    let k = std::env::var("OPENDECK_AU05_KEY").ok().as_deref().and_then(parse_hex_key).filter(is_key)
        .or_else(|| studio_files().iter().find_map(|f| find_key(&std::fs::read(f).ok()?)));
    match k {
        Some(k) => Some(*FOUND.get_or_init(|| k)),
        None => {
            if !WARNED.swap(true, Ordering::Relaxed) {
                eprintln!("Ulanzi AU05: install Ulanzi Studio (its key is read from there) or set OPENDECK_AU05_KEY");
            }
            None
        }
    }
}

/// Key event -> (logical key, down). Rotations only report "down".
pub fn parse_event(m: &[u8]) -> Option<(usize, bool)> {
    if m.len() < 5 || m[0] != 0x8b || m[1] != 0x10 {
        return None;
    }
    let k = match m[4] {
        i @ 0..=2 => 2 - i as usize, // hardware numbers the keys right to left
        5 => 3,                      // knob left
        3 => 4,                      // knob press
        4 => 5,                      // knob right
        _ => return None,
    };
    Some((k, m[3] != 0))
}

pub struct Au05Deck {
    dev: HidDevice,
    key: Key,
    info: DeviceInfo,
    state: Vec<bool>,
    release_pending: Option<usize>,
    last_beat: Instant,
}

impl Au05Deck {
    pub fn new(dev: HidDevice, key: Key) -> Self {
        for r in init(&key) {
            let _ = dev.write(&r);
        }
        let info = DeviceInfo {
            vendor: "Ulanzi",
            name: "Ulanzi AU05 Vibe Key".into(),
            keys: KEYS,
            grid_keys: 3,
            cols: 3,
            rows: 1,
            image_size: 16, // no displays
            experimental: true,
        };
        Self { dev, key, info, state: vec![false; KEYS], release_pending: None, last_beat: Instant::now() }
    }
}

impl Drop for Au05Deck {
    /// Give the keypad its own shortcuts back.
    fn drop(&mut self) {
        let _ = self.dev.write(&hooks_mode(&self.key, false));
    }
}

impl Deck for Au05Deck {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn set_brightness(&mut self, _percent: u8) -> Result<()> {
        Ok(())
    }
    fn set_key_image(&mut self, _key: usize, _img: &RgbImage) -> Result<()> {
        Ok(())
    }
    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>> {
        // Without a heartbeat the keypad ignores hooks mode and types its stored shortcuts.
        if self.last_beat.elapsed() > Duration::from_secs(1) {
            self.last_beat = Instant::now();
            self.dev.write(&heartbeat(&self.key))?;
        }
        if let Some(k) = self.release_pending.take() {
            self.state[k] = false;
            return Ok(Some(self.state.clone()));
        }
        let mut buf = [0u8; 64];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        let Some((k, down)) = decode(&self.key, &buf[..n]).and_then(|m| parse_event(&m)) else { return Ok(None) };
        if matches!(k, 3 | 5) {
            self.state[k] = true;
            self.release_pending = Some(k);
        } else {
            self.state[k] = down;
        }
        Ok(Some(self.state.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Any key works for the framing tests; the real one is never in the source.
    const TEST_KEY: Key = [1, 2, 3, 4];
    #[test]
    fn framing_roundtrip() {
        let r = encode(&TEST_KEY, &[0x8b, 0x10, 0x71, 0x01, 0x02]);
        assert_eq!((r.len(), r[0]), (64, REPORT_ID));
        let m = decode(&TEST_KEY, &r).unwrap();
        assert_eq!(&m[..6], &[0x8b, 0x10, 0x71, 0x01, 0x02, 0]);
        assert_eq!(parse_event(&m), Some((0, true))); // leftmost key
        let m = decode(&TEST_KEY, &hooks_mode(&TEST_KEY, true)).unwrap();
        assert_eq!(&m[..5], &[0x01, 0x0b, 0x89, 0x04, 0x01]);
    }
    #[test]
    fn key_search() {
        assert!(!is_key(&TEST_KEY));
        assert_eq!(find_key(&[0u8; 100]), None);
        assert_eq!(parse_hex_key("zz"), None);
        // Uses the real key only if Ulanzi Studio is installed on this machine.
        if let Some(f) = studio_files().into_iter().find(|f| f.exists()) {
            let k = find_key(&std::fs::read(f).unwrap()).expect("key in Ulanzi Studio");
            let mut bin = vec![7u8; 40];
            bin.extend(k.iter().flat_map(|w| w.to_le_bytes()));
            assert_eq!(find_key(&bin), Some(k));
            let hex: String = k.iter().flat_map(|w| w.to_le_bytes()).map(|b| format!("{b:02x}")).collect();
            assert_eq!(parse_hex_key(&hex), Some(k));
        }
    }
    #[test]
    fn events() {
        assert_eq!(parse_event(&[0x8b, 0x10, 0x6f, 0x01, 0x00]), Some((2, true)));
        assert_eq!(parse_event(&[0x8b, 0x10, 0x6f, 0x00, 0x00]), Some((2, false)));
        assert_eq!(parse_event(&[0x8b, 0x10, 0x73, 0x01, 0x05]), Some((3, true)));
        assert_eq!(parse_event(&[0x8b, 0x10, 0x6e, 0x01, 0x03]), Some((4, true)));
        assert_eq!(parse_event(&[0x8b, 0x10, 0x72, 0x01, 0x04]), Some((5, true)));
        assert_eq!(parse_event(&[0x0b, 0x7b, 0x68, 0x0f, 0x00]), None);
    }
}
