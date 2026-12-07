//! Mirabox / Ajazz / Soomfon / Redragon decks ("CRT" command protocol).
//!
//! Only the Mirabox HSV293S is verified on real hardware by this project. The other
//! models follow the community drivers (mirajazz, opendeck-akp03/akp05/akp153) and are
//! marked experimental; check them with `opendeckd --test-pattern VID:PID`.
//!
//! Logical key numbering (what profiles use):
//!   0 .. cols*rows            grid keys, left-to-right, top-to-bottom
//!   then `extras`             side-strip keys or plain buttons
//!   then 3 per dial           [turn left, press, turn right]
use super::{Deck, DeviceInfo, Lcd};
use anyhow::Result;
use hidapi::HidDevice;
use image::{imageops, RgbImage};
use std::time::{Duration, Instant};

pub struct Model {
    pub vid: u16,
    pub pid: u16,
    pub vendor: &'static str,
    pub name: &'static str,
    pub cols: usize,
    pub rows: usize,
    /// Physical buttons after the grid (side strip, or buttons without a display).
    pub extras: usize,
    /// Key image edge in pixels; `extra_image` for strip keys (0 = same).
    pub image: u32,
    pub extra_image: u32,
    /// Clockwise degrees applied to the picture before sending (0/90/180/270).
    pub rotation: u16,
    /// 1: 512-byte packets, 2: 1024-byte packets; both send one report per key, when it is let go
    /// (HSV293S, checked on hardware), so holding cannot be seen. 3: 1024, press + release.
    pub proto: u8,
    /// Logical key -> 1-based image slot sent in BAT. Keys past the end have no display.
    pub slots: &'static [u8],
    /// Logical key -> input code reported when pressed. Empty = same as `slots`.
    pub codes: &'static [u8],
    /// Per dial: (turn-left code, turn-right code, press codes).
    pub dials: &'static [(u8, u8, &'static [u8])],
    /// One screen behind the keys whose boot logo fills the gaps (raw BGR888, sent with `rotation`).
    pub lcd: Option<Lcd>,
}

impl Model {
    pub fn packet(&self) -> usize {
        if self.proto >= 2 { 1024 } else { 512 }
    }
    fn grid(&self) -> usize {
        self.cols * self.rows
    }
    fn buttons(&self) -> usize {
        self.grid() + self.extras
    }
    pub fn keys(&self) -> usize {
        self.buttons() + 3 * self.dials.len()
    }
    /// Input report code -> (logical key, momentary). Momentary keys report no release.
    pub fn decode(&self, code: u8) -> Option<(usize, bool)> {
        if code == 0 {
            return None;
        }
        let codes = if self.codes.is_empty() { self.slots } else { self.codes };
        if let Some(k) = codes.iter().position(|&c| c == code).filter(|&k| k < self.buttons()) {
            return Some((k, self.proto < 3));
        }
        let base = self.buttons();
        self.dials.iter().enumerate().find_map(|(d, (l, r, press))| {
            let off = if code == *l { 0 } else if press.contains(&code) { 1 } else if code == *r { 2 } else { return None };
            Some((base + 3 * d + off, true))
        })
    }
}

/// HSV293S / AKP153: hardware numbers columns right-to-left; the 6th column is the side strip (16..18).
const HSV: &[u8] = &[13, 10, 7, 4, 1, 14, 11, 8, 5, 2, 15, 12, 9, 6, 3, 16, 17, 18];
const AKP03_DIALS: &[(u8, u8, &[u8])] = &[(0x90, 0x91, &[0x33]), (0x50, 0x51, &[0x35]), (0x60, 0x61, &[0x34])];
const AKP05_DIALS: &[(u8, u8, &[u8])] =
    &[(0xa0, 0xa1, &[0x37, 0x40]), (0x50, 0x51, &[0x35, 0x41]), (0x90, 0x91, &[0x33, 0x42]), (0x70, 0x71, &[0x36, 0x43])];

const fn hsv(vid: u16, pid: u16, vendor: &'static str, name: &'static str) -> Model {
    Model { vid, pid, vendor, name, cols: 5, rows: 3, extras: 3, image: 85, extra_image: 0, rotation: 270, proto: 1, slots: HSV, codes: &[], dials: &[], lcd: None }
}
/// HSV293S screen: 854x480 upright (StreamDock SDK "293S V2": boot logo 854x480, 270°, raw BGR888).
/// Key centres lined up on a real HSV293S with a calibration picture (6 columns counting the side
/// strip, 3 rows); other units may differ by a few px: OPENDECK_LCD=x0,y0,dx,dy or Profile::lcd_fit.
const HSV293S_LCD: Lcd = Lcd { w: 854, h: 480, x0: 73, y0: 91, dx: 148, dy: 149, key: 85, side: 80 };
const fn hsv_rev2(vid: u16, pid: u16, name: &'static str) -> Model {
    Model { image: 95, extra_image: 82, proto: 3, ..hsv(vid, pid, "Ajazz", name) }
}
/// AKP03 / N3: 3x2 display keys, 3 plain buttons, 3 dials.
const fn n3(vid: u16, pid: u16, vendor: &'static str, name: &'static str, proto: u8) -> Model {
    let (image, rotation) = if proto >= 3 { (64, 90) } else { (60, 0) };
    Model {
        vid, pid, vendor, name, cols: 3, rows: 2, extras: 3, image, extra_image: 0, rotation, proto, lcd: None,
        slots: &[1, 2, 3, 4, 5, 6],
        codes: &[1, 2, 3, 4, 5, 6, 0x25, 0x30, 0x31],
        dials: AKP03_DIALS,
    }
}
/// AKP05 / N4: 5x2 display keys, 4 dials (dial screens/touch strip not driven yet).
const fn n4(vid: u16, pid: u16, vendor: &'static str, name: &'static str) -> Model {
    Model {
        vid, pid, vendor, name, cols: 5, rows: 2, extras: 0, image: 112, extra_image: 0, rotation: 180, proto: 3, lcd: None,
        slots: &[11, 12, 13, 14, 15, 6, 7, 8, 9, 10],
        codes: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10],
        dials: AKP05_DIALS,
    }
}

/// Add your device here after checking `opendeckd --list-hid`.
pub const MODELS: &[Model] = &[
    // Side keys take 80x80 (StreamDock SDK StreamDock293s.secondscreen_image_format).
    Model { lcd: Some(HSV293S_LCD), extra_image: 80, ..hsv(0x5548, 0x6670, "Mirabox", "Mirabox HSV293S") },
    hsv(0x5548, 0x6674, "Ajazz", "Ajazz AKP153"),
    hsv(0x0300, 0x1010, "Ajazz", "Ajazz AKP153E"),
    hsv(0x0300, 0x1020, "Ajazz", "Ajazz AKP153R"),
    hsv_rev2(0x0300, 0x3010, "Ajazz AKP153E rev2"),
    hsv_rev2(0x0300, 0x3011, "Ajazz AKP153R rev2"),
    Model {
        vid: 0x5548, pid: 0x6672, vendor: "Ajazz", name: "Ajazz AKP815", cols: 3, rows: 5, extras: 0, image: 100, extra_image: 0,
        rotation: 180, proto: 1, slots: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15], codes: &[], dials: &[], lcd: None,
    },
    n3(0x0300, 0x1001, "Ajazz", "Ajazz AKP03", 2),
    n3(0x0300, 0x1002, "Ajazz", "Ajazz AKP03E", 2),
    n3(0x0300, 0x1003, "Ajazz", "Ajazz AKP03R", 2),
    n3(0x0300, 0x3002, "Ajazz", "Ajazz AKP03E rev2", 3),
    n3(0x0300, 0x3003, "Ajazz", "Ajazz AKP03R rev2", 3),
    n3(0x6602, 0x1000, "Mirabox", "Mirabox N3", 2),
    n3(0x6602, 0x1002, "Mirabox", "Mirabox N3", 2),
    n3(0x6603, 0x1002, "Mirabox", "Mirabox N3", 3),
    n3(0x6603, 0x1003, "Mirabox", "Mirabox N3EN", 3),
    n4(0x0300, 0x3006, "Ajazz", "Ajazz AKP05"),
    n4(0x0300, 0x3004, "Ajazz", "Ajazz AKP05E"),
    n4(0x0300, 0x3013, "Ajazz", "Ajazz AKP05E Pro"),
    n4(0x0300, 0x3014, "Ajazz", "Ajazz AKP05CN Pro"),
    n4(0x6602, 0x1001, "Mirabox", "Mirabox N4"),
    n4(0x6603, 0x1007, "Mirabox", "Mirabox N4E"),
    n4(0x5548, 0x1008, "Mirabox", "Mirabox N4 Pro"),
    n4(0x5548, 0x1021, "Mirabox", "Mirabox N4 Pro E"),
    n4(0x5548, 0x1004, "VSDInside", "VSDInside N4"),
    n4(0x5548, 0x1023, "VSDInside", "VSDInside N4 Pro"),
    n4(0x0b00, 0x1003, "Mars Gaming", "Mars Gaming MSD-Pro"),
    n4(0x1500, 0x3002, "Soomfon", "Soomfon CN003"),
    n4(0x1500, 0x3007, "Streonor", "Streonor S10 Pro"),
    n4(0x0200, 0x3001, "Redragon", "Redragon SS552"),
];

pub fn model(vid: u16, pid: u16) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.vid == vid && m.pid == pid)
}

fn rotate(img: &RgbImage, deg: u16) -> RgbImage {
    match deg % 360 {
        90 => imageops::rotate90(img),
        180 => imageops::rotate180(img),
        270 => imageops::rotate270(img),
        _ => img.clone(),
    }
}

/// Developer overrides for bring-up on new models: OPENDECK_ROT=0|90|180|270, OPENDECK_SIZE=<px>.
fn env_num(name: &str) -> Option<u32> {
    std::env::var(name).ok()?.parse().ok()
}

/// `CRT\0\0` + command + arguments, padded to one report (report id 0 prepended).
pub fn command(cmd: &[u8], args: &[u8], packet: usize) -> Vec<u8> {
    let mut p = vec![0u8; packet + 1];
    p[1..4].copy_from_slice(b"CRT");
    p[6..6 + cmd.len()].copy_from_slice(cmd);
    p[6 + cmd.len()..6 + cmd.len() + args.len()].copy_from_slice(args);
    p
}

pub fn brightness_packet(percent: u8, packet: usize) -> Vec<u8> {
    command(b"LIG", &[0, 0, percent.min(100)], packet)
}

/// Header announcing `len` bytes of JPEG for 1-based image slot `slot`.
pub fn image_header(slot: u8, len: usize, packet: usize) -> Vec<u8> {
    command(b"BAT", &[0, 0, (len >> 8) as u8, len as u8, slot], packet)
}

/// Header announcing `len` bytes of boot logo (stored in the deck's flash).
pub fn logo_header(len: usize, packet: usize) -> Vec<u8> {
    command(b"LOG", &[(len >> 24) as u8, (len >> 16) as u8, (len >> 8) as u8, len as u8, 1], packet)
}

/// Upright full-screen picture -> raw BGR888 bytes in the deck's orientation.
pub fn logo_bytes(img: &RgbImage, lcd: &Lcd, rotation: u16) -> Vec<u8> {
    let img = if img.dimensions() == (lcd.w, lcd.h) { img.clone() } else { imageops::resize(img, lcd.w, lcd.h, imageops::FilterType::Triangle) };
    rotate(&img, rotation).pixels().flat_map(|p| [p[2], p[1], p[0]]).collect()
}

pub fn data_packets(data: &[u8], packet: usize) -> Vec<Vec<u8>> {
    data.chunks(packet)
        .map(|c| {
            let mut p = vec![0u8; packet + 1];
            p[1..1 + c.len()].copy_from_slice(c);
            p
        })
        .collect()
}

/// Input report: "ACK", byte 9 = input code, byte 10 = state (protocol 3: 0 = released).
pub fn parse_input(buf: &[u8]) -> Option<(u8, bool)> {
    if buf.len() < 11 || &buf[..3] != b"ACK" {
        return None;
    }
    Some((buf[9], buf[10] != 0))
}

pub struct MiraboxDeck {
    dev: HidDevice,
    info: DeviceInfo,
    m: &'static Model,
    state: Vec<bool>,
    rotation: u16,
    /// Momentary inputs (no release event): report a release on the next read.
    release_pending: Option<usize>,
    last_ping: Instant,
}

impl MiraboxDeck {
    pub fn new(dev: HidDevice, m: &'static Model) -> Self {
        let info = DeviceInfo {
            vendor: m.vendor,
            name: m.name.into(),
            keys: m.keys(),
            grid_keys: m.grid(),
            cols: m.cols,
            rows: m.rows,
            image_size: env_num("OPENDECK_SIZE").unwrap_or(m.image),
            dials: m.dials.len(),
            experimental: !(m.vid == 0x5548 && m.pid == 0x6670),
            lcd: m.lcd.map(Lcd::with_env),
        };
        let rotation = env_num("OPENDECK_ROT").map(|r| r as u16).unwrap_or(m.rotation);
        let d = Self { dev, info, m, state: vec![false; m.keys()], rotation, release_pending: None, last_ping: Instant::now() };
        let _ = d.dev.write(&d.cmd(b"DIS", &[]));
        d
    }

    fn cmd(&self, cmd: &[u8], args: &[u8]) -> Vec<u8> {
        command(cmd, args, self.m.packet())
    }

    fn send_image(&mut self, slot: u8, img: &RgbImage, size: u32, rotation: u16) -> Result<()> {
        let img = rotate(&imageops::resize(img, size, size, imageops::FilterType::Triangle), rotation);
        let jpeg = crate::render::encode_jpeg(&img, 90)?;
        let packet = self.m.packet();
        self.dev.write(&image_header(slot, jpeg.len(), packet))?;
        for p in data_packets(&jpeg, packet) {
            self.dev.write(&p)?;
        }
        Ok(())
    }
}

impl Deck for MiraboxDeck {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn set_brightness(&mut self, percent: u8) -> Result<()> {
        self.dev.write(&brightness_packet(percent, self.m.packet()))?;
        Ok(())
    }
    fn set_key_image(&mut self, key: usize, img: &RgbImage) -> Result<()> {
        let Some(&slot) = self.m.slots.get(key) else { return Ok(()) }; // no display
        let size = if key >= self.m.grid() && self.m.extra_image > 0 { self.m.extra_image } else { self.info.image_size };
        self.send_image(slot, img, size, self.rotation)
    }
    fn set_raw_slot_image(&mut self, slot: usize, img: &RgbImage, size: u32, rotation: u16) -> Result<()> {
        self.send_image(slot as u8 + 1, img, size, rotation)
    }
    fn clear(&mut self) -> Result<()> {
        // CLE with key 0xFF = all keys; newer protocols need STP to apply it.
        self.dev.write(&self.cmd(b"CLE", &[0, 0, 0, 0xff]))?;
        if self.m.proto >= 2 {
            self.dev.write(&self.cmd(b"STP", &[]))?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.dev.write(&self.cmd(b"STP", &[]))?;
        Ok(())
    }
    fn set_logo(&mut self, img: &RgbImage) -> Result<()> {
        let Some(lcd) = self.m.lcd else { anyhow::bail!("this deck has no full-screen background") };
        let data = logo_bytes(img, &lcd, self.m.rotation);
        // A wrong size can leave the deck unable to boot: never send anything but the exact frame.
        anyhow::ensure!(data.len() == (lcd.w * lcd.h * 3) as usize, "logo is {} bytes, expected {}", data.len(), lcd.w * lcd.h * 3);
        let packet = self.m.packet();
        self.dev.write(&logo_header(data.len(), packet))?;
        for p in data_packets(&data, packet) {
            self.dev.write(&p)?;
        }
        self.dev.write(&self.cmd(b"STP", &[]))?;
        Ok(())
    }
    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>> {
        if self.m.proto >= 2 && self.last_ping.elapsed() > Duration::from_secs(10) {
            self.last_ping = Instant::now();
            self.dev.write(&self.cmd(b"CONNECT", &[]))?;
        }
        if let Some(k) = self.release_pending.take() {
            self.state[k] = false;
            return Ok(Some(self.state.clone()));
        }
        let mut buf = [0u8; 1024];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        let Some((code, down)) = parse_input(&buf[..n]) else { return Ok(None) };
        let Some((k, momentary)) = self.m.decode(code) else { return Ok(None) };
        if momentary && !down && self.m.proto >= 3 {
            return Ok(None); // dial "released": already reported as a momentary press
        }
        if momentary {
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
    #[test]
    fn command_layout() {
        let p = brightness_packet(50, 512);
        assert_eq!(p.len(), 513);
        assert_eq!(&p[1..4], b"CRT");
        assert_eq!(&p[6..9], b"LIG");
        assert_eq!(p[11], 50);
        let c = command(b"CONNECT", &[], 1024);
        assert_eq!((c.len(), &c[6..13]), (1025, &b"CONNECT"[..]));
    }
    #[test]
    fn header_and_data() {
        let h = image_header(2, 0x1234, 512);
        assert_eq!(&h[6..9], b"BAT");
        assert_eq!(&h[11..14], &[0x12, 0x34, 2]);
        assert_eq!(data_packets(&vec![1u8; 1100], 512).len(), 3);
        assert_eq!(data_packets(&vec![1u8; 1100], 1024).len(), 2);
    }
    #[test]
    fn logo_packet_and_pixels() {
        // keydeck / StreamDock: CRT 00 00 LOG, u32 BE length, target 1. 854*480*3 = 0x12C3C0.
        let h = logo_header(854 * 480 * 3, 512);
        assert_eq!(&h[1..12], b"CRT\0\0LOG\0\x12\xc3");
        assert_eq!((h[12], h[13]), (0xc0, 1));
        let lcd = model(0x5548, 0x6670).unwrap().lcd.unwrap();
        let mut img = RgbImage::new(854, 480);
        img.put_pixel(0, 0, image::Rgb([1, 2, 3])); // upright top-left
        let b = logo_bytes(&img, &lcd, 270);
        assert_eq!(b.len(), 854 * 480 * 3);
        // rotate270 puts the top-left corner at bottom-left of the 480x854 frame; BGR order.
        let at = (853 * 480) * 3;
        assert_eq!(&b[at..at + 3], &[3, 2, 1]);
        // Keys sit inside the screen: top-left grid key and last side key.
        assert_eq!(lcd.key_rect(0, 5, 3), (73 - 42, 91 - 42, 85));
        let (x, y, e) = lcd.key_rect(17, 5, 3);
        assert_eq!(e, 80, "side keys are cut at their own size");
        assert!(x + e <= lcd.w && y + e <= lcd.h);
    }
    #[test]
    fn hsv293s_mapping_matches_photo() {
        // Label 13 (slot 13) is top-left, label 1 top-right, 3 bottom-right; strip slots 16..18.
        let m = model(0x5548, 0x6670).unwrap();
        assert_eq!((m.slots[0], m.slots[4], m.slots[14], m.slots[15]), (13, 1, 3, 16));
        for k in 0..18 {
            assert_eq!(m.decode(m.slots[k]), Some((k, true)));
        }
        assert_eq!(m.decode(19), None);
        assert_eq!(m.decode(0), None);
    }
    #[test]
    fn dials_and_plain_buttons() {
        let m = model(0x0300, 0x3002).unwrap(); // AKP03E rev2: 6 display keys, 3 buttons, 3 dials
        assert_eq!(m.keys(), 9 + 9);
        assert_eq!(m.decode(0x25), Some((6, false)));
        assert_eq!(m.decode(0x90), Some((9, true))); // dial 0 left
        assert_eq!(m.decode(0x33), Some((10, true))); // dial 0 press
        assert_eq!(m.decode(0x61), Some((17, true))); // dial 2 right
        let n4 = model(0x0300, 0x3006).unwrap();
        assert_eq!(n4.decode(1), Some((0, false))); // input code is not the image slot
        assert_eq!(n4.slots[0], 11);
        assert_eq!(n4.decode(0x41), Some((10 + 4, true))); // touch segment 1 = dial 1 press
    }
    #[test]
    fn unique_ids() {
        for (i, a) in MODELS.iter().enumerate() {
            assert!(MODELS[i + 1..].iter().all(|b| (a.vid, a.pid) != (b.vid, b.pid)), "{}", a.name);
            assert!(a.slots.len() <= a.cols * a.rows + a.extras);
        }
    }
    #[test]
    fn input() {
        let mut b = [0u8; 16];
        b[..3].copy_from_slice(b"ACK");
        b[9] = 3;
        b[10] = 1;
        assert_eq!(parse_input(&b), Some((3, true)));
        b[10] = 0;
        assert_eq!(parse_input(&b), Some((3, false)));
        b[0] = 0; // missing ACK prefix
        assert_eq!(parse_input(&b), None);
    }
}
