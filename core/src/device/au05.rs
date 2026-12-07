//! Ulanzi AU05 Vibe Key (VID fff1, PID 00dd): 3 keys + 1 knob, no displays.
//!
//! Protocol (from captures and Ulanzi Studio's own encoder, for interoperability):
//! vendor interface usage page 0xfffc, report id 0x55, 64-byte messages encrypted with
//! TEA (32 rounds, little-endian words, 8-byte blocks, ECB; the last block is cut to fit
//! the 63-byte report). Without "hooks mode" the keypad types its stored shortcuts; with
//! hooks mode on (after the dongle handshake, and with a heartbeat every second) it
//! reports keys as `8b 10 <code> <1=down|0=up> <index>` instead.
//!
//! The keypad stands upright: knob on top, three keys under it, so the grid is 1 column x 3 rows.
//! Logical keys: 0..3 = keys top to bottom, then the knob as [turn left, press, turn right].
use super::{Battery, Deck, DeviceInfo};
use anyhow::Result;
use hidapi::HidDevice;
use image::RgbImage;
use std::time::{Duration, Instant};

pub const VID: u16 = 0xfff1;
pub const PID: u16 = 0x00dd;
const USAGE_PAGE: u16 = 0xfffc;
const REPORT_ID: u8 = 0x55;
const KEY: [u32; 4] = [0xcaa5baca, 0xbc2a8a6d, 0xca5a9eba, 0x9bb88bca];
const DELTA: u32 = 0x9e37_79b9;
const KEYS: usize = 6;

pub fn matches(vid: u16, pid: u16, usage_page: u16) -> bool {
    vid == VID && pid == PID && usage_page == USAGE_PAGE
}

fn tea_encrypt(b: &mut [u8]) {
    let (mut v0, mut v1) = (u32::from_le_bytes(b[..4].try_into().unwrap()), u32::from_le_bytes(b[4..8].try_into().unwrap()));
    let mut sum = 0u32;
    for _ in 0..32 {
        sum = sum.wrapping_add(DELTA);
        v0 = v0.wrapping_add((v1 << 4).wrapping_add(KEY[0]) ^ v1.wrapping_add(sum) ^ (v1 >> 5).wrapping_add(KEY[1]));
        v1 = v1.wrapping_add((v0 << 4).wrapping_add(KEY[2]) ^ v0.wrapping_add(sum) ^ (v0 >> 5).wrapping_add(KEY[3]));
    }
    b[..4].copy_from_slice(&v0.to_le_bytes());
    b[4..8].copy_from_slice(&v1.to_le_bytes());
}

fn tea_decrypt(b: &mut [u8]) {
    let (mut v0, mut v1) = (u32::from_le_bytes(b[..4].try_into().unwrap()), u32::from_le_bytes(b[4..8].try_into().unwrap()));
    let mut sum = DELTA.wrapping_mul(32);
    for _ in 0..32 {
        v1 = v1.wrapping_sub((v0 << 4).wrapping_add(KEY[2]) ^ v0.wrapping_add(sum) ^ (v0 >> 5).wrapping_add(KEY[3]));
        v0 = v0.wrapping_sub((v1 << 4).wrapping_add(KEY[0]) ^ v1.wrapping_add(sum) ^ (v1 >> 5).wrapping_add(KEY[1]));
        sum = sum.wrapping_sub(DELTA);
    }
    b[..4].copy_from_slice(&v0.to_le_bytes());
    b[4..8].copy_from_slice(&v1.to_le_bytes());
}

/// Plain message -> HID report: report id + first 63 bytes of the encrypted 64-byte message.
pub fn encode(msg: &[u8]) -> Vec<u8> {
    let mut m = [0u8; 64];
    m[..msg.len()].copy_from_slice(msg);
    m.chunks_mut(8).for_each(tea_encrypt);
    let mut out = vec![REPORT_ID];
    out.extend_from_slice(&m[..63]);
    out
}

/// HID report -> plain message (whole blocks only).
pub fn decode(report: &[u8]) -> Option<Vec<u8>> {
    if report.first() != Some(&REPORT_ID) || report.len() < 9 {
        return None;
    }
    let mut m = report[1..].to_vec();
    m.truncate((m.len() / 8) * 8);
    m.chunks_mut(8).for_each(tea_decrypt);
    Some(m)
}

/// Dongle handshake Ulanzi Studio sends first: `06 02 05 01 <n & 0xf> <n as u32 LE>`.
pub fn dongle_auth(n: u32) -> Vec<u8> {
    let b = n.to_le_bytes();
    encode(&[0x06, 0x02, 0x05, 0x01, (n & 0xf) as u8, b[0], b[1], b[2], b[3]])
}

/// Everything sent on connect: handshake, then hooks mode on.
pub fn init() -> Vec<Vec<u8>> {
    vec![dongle_auth(0x5a17_c0de), encode(&[0x06, 0x03, 0x0a, 0x01]), heartbeat(), hooks_mode(true)]
}

/// "Host app alive", sent about once a second while Ulanzi Studio runs.
pub fn heartbeat() -> Vec<u8> {
    encode(&[0x06, 0x01, 0x23, 0x00, 0x01])
}

pub fn hooks_mode(on: bool) -> Vec<u8> {
    encode(&[0x01, 0x0b, 0x89, 0x04, on as u8])
}

/// Battery query, as Ulanzi Studio sends it (`+[MessageHelper getDeviceBatteryMessage]`).
pub fn battery_query() -> Vec<u8> {
    encode(&[0x01, 0x01, 0x02, 0x01])
}

/// Battery reply (layout from Studio's `-[MessageHandler handleDeviceMessage:length:]`):
/// `81 01 02 11 <mV u16 LE> <percent u16 LE> <? u16> <charging> <flags: bit3 full, bit2 off, bits0-1 low>`.
pub fn parse_battery(m: &[u8]) -> Option<Battery> {
    if m.len() < 12 || m[..4] != [0x81, 0x01, 0x02, 0x11] {
        return None;
    }
    let percent = u16::from_le_bytes([m[6], m[7]]);
    (percent <= 100).then_some(Battery { percent: percent as u8, charging: m[10] != 0 })
}

/// Key event -> (logical key, down). Rotations only report "down".
pub fn parse_event(m: &[u8]) -> Option<(usize, bool)> {
    if m.len() < 5 || m[0] != 0x8b || m[1] != 0x10 {
        return None;
    }
    let k = match m[4] {
        // Hardware numbers the keys right to left, i.e. top to bottom on the upright keypad.
        i @ 0..=2 => i as usize,
        5 => 3,                      // knob left
        3 => 4,                      // knob press
        4 => 5,                      // knob right
        _ => return None,
    };
    Some((k, m[3] != 0))
}

pub struct Au05Deck {
    dev: HidDevice,
    info: DeviceInfo,
    state: Vec<bool>,
    release_pending: Option<usize>,
    last_beat: Instant,
    battery: Option<Battery>,
    /// None = ask at the next read.
    last_battery_ask: Option<Instant>,
}

impl Au05Deck {
    pub fn new(dev: HidDevice) -> Self {
        for r in init() {
            let _ = dev.write(&r);
        }
        let info = DeviceInfo {
            vendor: "Ulanzi",
            name: "Ulanzi AU05 Vibe Key".into(),
            keys: KEYS,
            grid_keys: 3,
            cols: 1,
            rows: 3,
            image_size: 16, // no displays
            dials: 1,
            experimental: true,
            lcd: None,
        };
        Self { dev, info, state: vec![false; KEYS], release_pending: None, last_beat: Instant::now(), battery: None, last_battery_ask: None }
    }
}

impl Drop for Au05Deck {
    /// Give the keypad its own shortcuts back.
    fn drop(&mut self) {
        let _ = self.dev.write(&hooks_mode(false));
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
    fn battery(&self) -> Option<Battery> {
        self.battery
    }
    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>> {
        // ponytail: polled every 30 s; the keypad sends no battery report on its own.
        if self.last_battery_ask.is_none_or(|t| t.elapsed() > Duration::from_secs(30)) {
            self.last_battery_ask = Some(Instant::now());
            self.dev.write(&battery_query())?;
        }
        // Without a heartbeat the keypad ignores hooks mode and types its stored shortcuts.
        if self.last_beat.elapsed() > Duration::from_secs(1) {
            self.last_beat = Instant::now();
            self.dev.write(&heartbeat())?;
        }
        if let Some(k) = self.release_pending.take() {
            self.state[k] = false;
            return Ok(Some(self.state.clone()));
        }
        let mut buf = [0u8; 64];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        let Some(m) = decode(&buf[..n]) else { return Ok(None) };
        if let Some(b) = parse_battery(&m) {
            self.battery = Some(b);
            return Ok(None);
        }
        let Some((k, down)) = parse_event(&m) else { return Ok(None) };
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
    fn report(hex: &str) -> Vec<u8> {
        hex.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }
    #[test]
    fn decrypts_captured_reports() {
        // Captured heartbeat: an all-zero block encrypts to 38 90 c4 99 a3 60 aa ad.
        let mut z = [0u8; 8];
        tea_encrypt(&mut z);
        assert_eq!(z, [0x38, 0x90, 0xc4, 0x99, 0xa3, 0x60, 0xaa, 0xad]);
        let r = encode(&[0x8b, 0x10, 0x71, 0x01, 0x02]);
        assert_eq!(r.len(), 64);
        let m = decode(&r).unwrap();
        assert_eq!(&m[..6], &[0x8b, 0x10, 0x71, 0x01, 0x02, 0]);
        assert_eq!(parse_event(&m), Some((2, true))); // bottom (leftmost) key
    }
    #[test]
    fn hooks_mode_report() {
        let m = decode(&hooks_mode(true)).unwrap();
        assert_eq!(&m[..5], &[0x01, 0x0b, 0x89, 0x04, 0x01]);
        assert_eq!(report("55")[0], REPORT_ID);
    }
    #[test]
    fn battery() {
        // Captured on hardware: 4148 mV, 100 %, not charging.
        assert_eq!(&decode(&battery_query()).unwrap()[..4], &[0x01, 0x01, 0x02, 0x01]);
        let mut m = [0x81, 0x01, 0x02, 0x11, 0x34, 0x10, 0x64, 0x00, 0xf6, 0x01, 0x00, 0x00];
        assert_eq!(parse_battery(&m), Some(Battery { percent: 100, charging: false }));
        m[6] = 80;
        m[10] = 1;
        assert_eq!(parse_battery(&m), Some(Battery { percent: 80, charging: true }));
        m[6] = 0xff; // not a percentage
        assert_eq!(parse_battery(&m), None);
        assert_eq!(parse_battery(&[0x06, 0x01, 0x23, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0]), None);
    }
    #[test]
    fn events() {
        assert_eq!(parse_event(&[0x8b, 0x10, 0x6f, 0x01, 0x00]), Some((0, true))); // top key
        assert_eq!(parse_event(&[0x8b, 0x10, 0x6f, 0x00, 0x00]), Some((0, false)));
        assert_eq!(parse_event(&[0x8b, 0x10, 0x73, 0x01, 0x05]), Some((3, true)));
        assert_eq!(parse_event(&[0x8b, 0x10, 0x6e, 0x01, 0x03]), Some((4, true)));
        assert_eq!(parse_event(&[0x8b, 0x10, 0x72, 0x01, 0x04]), Some((5, true)));
        assert_eq!(parse_event(&[0x0b, 0x7b, 0x68, 0x0f, 0x00]), None);
    }
}
