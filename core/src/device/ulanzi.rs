//! Ulanzi D200 (VID 2207, PID 0019).
//!
//! EXPERIMENTAL: follows the community reverse engineering in redphx/strmdck and
//! jcalado/companion-surface-d200 (MIT); not verified on hardware by this project.
//! The deck takes a whole page at once as a ZIP (manifest.json + PNG icons), so images
//! are collected by `set_key_image` and uploaded in `flush`.
//!
//! Packets are 1024 bytes: `7c 7c`, command (u16 BE), length (u32 LE), payload.
//! Continuation packets of a long payload are raw 1024-byte slices without a header.
use super::{Deck, DeviceInfo};
use anyhow::Result;
use hidapi::HidDevice;
use image::{imageops, RgbImage};
use std::time::{Duration, Instant};

pub const VID: u16 = 0x2207;
pub const PID: u16 = 0x0019;
const PACKET: usize = 1024;
const HEADER: usize = 8;
const COLS: usize = 5;
/// 5 + 5 + 3: the last two cells of the bottom row are the clock/stats window.
const KEYS: usize = 13;
const ICON: u32 = 196;

const SET_BUTTONS: u16 = 0x0001;
const SMALL_WINDOW: u16 = 0x0006;
const BRIGHTNESS: u16 = 0x000a;
const IN_BUTTON: u16 = 0x0101;

pub fn matches(vid: u16, pid: u16, interface: i32, usage_page: u16) -> bool {
    // Interface 1 is a plain HID keyboard; the deck protocol lives on interface 0 (vendor usage page).
    vid == VID && pid == PID && (interface == 0 || (interface < 0 && usage_page >= 0xff00))
}

/// Header packet carrying the start of `data`; `total` is the full payload length.
pub fn packet(cmd: u16, total: usize, data: &[u8]) -> Vec<u8> {
    let mut p = vec![0u8; PACKET + 1]; // + report id 0
    p[1] = 0x7c;
    p[2] = 0x7c;
    p[3..5].copy_from_slice(&cmd.to_be_bytes());
    p[5..9].copy_from_slice(&(total as u32).to_le_bytes());
    let n = data.len().min(PACKET - HEADER);
    p[1 + HEADER..1 + HEADER + n].copy_from_slice(&data[..n]);
    p
}

/// Header packet followed by headerless continuation packets.
pub fn packets(cmd: u16, data: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![packet(cmd, data.len(), data)];
    for c in data.get(PACKET - HEADER..).unwrap_or_default().chunks(PACKET) {
        let mut p = vec![0u8; PACKET + 1];
        p[1..1 + c.len()].copy_from_slice(c);
        out.push(p);
    }
    out
}

/// Firmware quirk: the first byte of every continuation packet must not be 0x00 or 0x7c.
pub fn payload_safe(data: &[u8]) -> bool {
    (PACKET - HEADER..data.len()).step_by(PACKET).all(|i| data[i] != 0x00 && data[i] != 0x7c)
}

/// Minimal ZIP writer (stored, no compression: the PNGs are already compressed).
pub fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut central) = (vec![], vec![]);
    for (name, data) in files {
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        let common = |v: &mut Vec<u8>| {
            v.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0x21, 0]); // version, flags, stored, time, date 1980-01-01
            v.extend_from_slice(&crc.to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(data.len() as u32).to_le_bytes());
            v.extend_from_slice(&(name.len() as u16).to_le_bytes());
            v.extend_from_slice(&[0, 0]); // extra length
        };
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        common(&mut out);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0]); // made by
        common(&mut central);
        central.extend_from_slice(&[0; 6]); // comment len, disk, internal attrs
        central.extend_from_slice(&[0; 4]); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let (cd_off, cd_len, n) = (out.len() as u32, central.len() as u32, files.len() as u16);
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&n.to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

/// Page archive: `manifest.json` keyed "col_row", icons under `icons/`.
pub fn page_zip(icons: &[Option<Vec<u8>>]) -> Vec<u8> {
    let mut manifest = serde_json::Map::new();
    let mut files = vec![];
    for (i, png) in icons.iter().enumerate() {
        let Some(png) = png else { continue };
        let name = format!("icons/{i}.png");
        manifest.insert(format!("{}_{}", i % COLS, i / COLS), serde_json::json!({"State": 0, "ViewParam": [{"Icon": name}]}));
        files.push((name, png.clone()));
    }
    files.insert(0, ("manifest.json".to_string(), serde_json::to_vec(&manifest).unwrap_or_default()));
    let base = files.clone();
    for pad in 0..64 {
        let z = zip(&files);
        if payload_safe(&z) {
            return z;
        }
        // Shift the byte positions with a filler file until no chunk starts with a bad byte.
        files = base.clone();
        files.insert(1, ("dummy.txt".into(), vec![b'x'; 8 * (pad + 1)]));
    }
    zip(&files)
}

/// Input: `7c 7c 01 01 len(4) state index type action`; action 1 = press, 0 = release.
pub fn parse_input(buf: &[u8]) -> Option<(usize, bool)> {
    if buf.len() < 12 || buf[..2] != [0x7c, 0x7c] || u16::from_be_bytes([buf[2], buf[3]]) != IN_BUTTON {
        return None;
    }
    if buf[10] != 0x01 {
        return None; // 0x02 = encoder (D200H variants), not handled yet
    }
    let k = buf[9] as usize;
    (k < KEYS).then_some((k, buf[11] == 0x01))
}

pub struct UlanziDeck {
    dev: HidDevice,
    info: DeviceInfo,
    icons: Vec<Option<Vec<u8>>>,
    state: Vec<bool>,
    last_ping: Option<Instant>,
}

impl UlanziDeck {
    pub fn new(dev: HidDevice) -> Self {
        let info = DeviceInfo {
            vendor: "Ulanzi",
            name: "Ulanzi D200".into(),
            keys: KEYS,
            grid_keys: KEYS,
            cols: COLS,
            rows: 3,
            image_size: ICON,
            dials: 0,
            experimental: true,
            lcd: None,
        };
        Self { dev, info, icons: vec![None; KEYS], state: vec![false; KEYS], last_ping: None }
    }

    fn send(&self, cmd: u16, data: &[u8]) -> Result<()> {
        for p in packets(cmd, data) {
            self.dev.write(&p)?;
        }
        Ok(())
    }
}

impl Deck for UlanziDeck {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn set_brightness(&mut self, percent: u8) -> Result<()> {
        self.send(BRIGHTNESS, percent.min(100).to_string().as_bytes())
    }
    fn set_key_image(&mut self, key: usize, img: &RgbImage) -> Result<()> {
        if key < KEYS {
            let img = imageops::resize(img, ICON, ICON, imageops::FilterType::Triangle);
            let mut png = std::io::Cursor::new(vec![]);
            img.write_to(&mut png, image::ImageFormat::Png)?;
            self.icons[key] = Some(png.into_inner());
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.send(SET_BUTTONS, &page_zip(&self.icons))
    }
    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>> {
        // The deck drops back to its own screen without a periodic small-window update.
        if self.last_ping.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
            self.last_ping = Some(Instant::now());
            self.send(SMALL_WINDOW, b"2|0|0|00:00:00|0")?;
        }
        let mut buf = [0u8; PACKET];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        let Some((k, down)) = parse_input(&buf[..n]) else { return Ok(None) };
        self.state[k] = down;
        Ok(Some(self.state.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn framing() {
        let data: Vec<u8> = (0..3000u32).map(|i| (i % 251) as u8 + 1).collect();
        let ps = packets(SET_BUTTONS, &data);
        assert_eq!(ps.len(), 3); // 1016 + 1024 + 960
        assert!(ps.iter().all(|p| p.len() == PACKET + 1 && p[0] == 0));
        assert_eq!(&ps[0][1..9], &[0x7c, 0x7c, 0, 1, 0xb8, 0x0b, 0, 0]); // len 3000 LE
        assert_eq!(ps[0][9], data[0]);
        assert_eq!(ps[1][1], data[1016]);
        assert_eq!(ps[2][1], data[2040]);
    }
    #[test]
    fn zip_is_readable_and_safe() {
        // Like real PNG data: noisy, with some bad bytes.
        let noise = |n: usize, seed: u32| (0..n as u32).map(|i| (i.wrapping_mul(2654435761).wrapping_add(seed) >> 13) as u8).collect::<Vec<u8>>();
        let z = page_zip(&[Some(noise(20000, 1)), None, Some(noise(30000, 7))]);
        assert!(payload_safe(&z));
        assert_eq!(&z[..4], b"PK\x03\x04");
        let eocd = z.len() - 22;
        assert_eq!(&z[eocd..eocd + 4], b"PK\x05\x06");
        let entries = u16::from_le_bytes([z[eocd + 10], z[eocd + 11]]);
        assert!(entries == 3 || entries == 4); // manifest + 2 icons (+ dummy)
        let name_len = u16::from_le_bytes([z[26], z[27]]) as usize;
        assert_eq!(&z[30..30 + name_len], b"manifest.json");
        let size = u32::from_le_bytes([z[22], z[23], z[24], z[25]]) as usize;
        let m: serde_json::Value = serde_json::from_slice(&z[30 + name_len..30 + name_len + size]).unwrap();
        assert_eq!(m["0_0"]["ViewParam"][0]["Icon"], "icons/0.png");
        assert_eq!(m["2_0"]["ViewParam"][0]["Icon"], "icons/2.png");
    }
    #[test]
    fn input() {
        let mut b = [0u8; 16];
        b[..4].copy_from_slice(&[0x7c, 0x7c, 0x01, 0x01]);
        b[9] = 7;
        b[10] = 1;
        b[11] = 1;
        assert_eq!(parse_input(&b), Some((7, true)));
        b[11] = 0;
        assert_eq!(parse_input(&b), Some((7, false)));
        b[10] = 2; // encoder
        assert_eq!(parse_input(&b), None);
        b[10] = 1;
        b[9] = 13;
        assert_eq!(parse_input(&b), None);
    }
}
