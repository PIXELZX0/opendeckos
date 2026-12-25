//! Mirabox / Ajazz-style decks ("CRT" command protocol).
//!
//! EXPERIMENTAL: the protocol follows community reverse-engineering notes and
//! has not been verified on real hardware by this project. Key numbering,
//! image orientation and USB IDs differ between models; adjust `MODELS`.
use super::{Deck, DeviceInfo, Input};
use anyhow::Result;
use hidapi::HidDevice;
use image::{imageops, RgbImage};

pub struct Model {
    pub vid: u16,
    pub pid: u16,
    pub name: &'static str,
    pub cols: usize,
    pub rows: usize,
    /// Extra keys after the grid (side strip), addressed by hardware slot = grid_keys + n.
    pub extras: usize,
    pub image: u32,
    /// Clockwise degrees applied to the picture before sending (0/90/180/270).
    pub rotation: u16,
    /// Hardware numbers columns right-to-left, top-to-bottom (observed on HSV293S).
    pub rtl_columns: bool,
}

/// Unverified USB IDs — add your device here after checking `opendeckd --list-hid`.
pub const MODELS: &[Model] = &[
    Model { vid: 0x5548, pid: 0x6670, name: "Mirabox HSV293S", cols: 5, rows: 3, extras: 3, image: 85, rotation: 270, rtl_columns: true },
    Model { vid: 0x5548, pid: 0x6603, name: "Mirabox N3", cols: 3, rows: 2, extras: 0, image: 60, rotation: 180, rtl_columns: false },
];

pub fn model(vid: u16, pid: u16) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.vid == vid && m.pid == pid)
}

const PACKET: usize = 512;

/// Logical key (row-major as seen upright) -> hardware slot.
pub fn slot_for(logical: usize, cols: usize, rows: usize, rtl_columns: bool) -> usize {
    if !rtl_columns || logical >= cols * rows {
        return logical; // extras (side strip) are addressed directly
    }
    let (r, c) = (logical / cols, logical % cols);
    (cols - 1 - c) * rows + r
}

pub fn logical_for(slot: usize, cols: usize, rows: usize, rtl_columns: bool) -> usize {
    if !rtl_columns || slot >= cols * rows {
        return slot;
    }
    let (col_from_right, r) = (slot / rows, slot % rows);
    r * cols + (cols - 1 - col_from_right)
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

/// `CRT\0\0` + 3-letter command + arguments, padded to one report (report id 0 prepended).
pub fn command(cmd: &[u8; 3], args: &[u8]) -> Vec<u8> {
    let mut p = vec![0u8; PACKET + 1];
    p[1..4].copy_from_slice(b"CRT");
    p[6..9].copy_from_slice(cmd);
    p[9..9 + args.len()].copy_from_slice(args);
    p
}

pub fn brightness_packet(percent: u8) -> Vec<u8> {
    command(b"LIG", &[0, 0, percent.min(100)])
}

/// Header announcing `len` bytes of JPEG for 1-based key slot `slot`.
pub fn image_header(slot: u8, len: usize) -> Vec<u8> {
    command(b"BAT", &[0, 0, (len >> 8) as u8, len as u8, slot])
}

pub fn data_packets(data: &[u8]) -> Vec<Vec<u8>> {
    data.chunks(PACKET)
        .map(|c| {
            let mut p = vec![0u8; PACKET + 1];
            p[1..1 + c.len()].copy_from_slice(c);
            p
        })
        .collect()
}

/// Input report: starts with "ACK", byte 9 = 1-based hardware slot.
/// Protocol v1 devices (e.g. HSV293S) report presses only, never releases.
/// Returns the 0-based hardware slot.
pub fn parse_input(buf: &[u8], slots: usize) -> Option<usize> {
    if buf.len() < 10 || &buf[..3] != b"ACK" {
        return None;
    }
    let k = buf[9] as usize;
    (1..=slots).contains(&k).then(|| k - 1)
}

pub struct MiraboxDeck {
    dev: HidDevice,
    info: DeviceInfo,
    state: Vec<bool>,
    cols: usize,
    rows: usize,
    rotation: u16,
    rtl: bool,
    /// v1 devices send no release event: report a release on the next read.
    release_pending: bool,
}

impl MiraboxDeck {
    pub fn new(dev: HidDevice, m: &Model) -> Self {
        let keys = m.cols * m.rows + m.extras;
        let info = DeviceInfo {
            vendor: "Mirabox",
            name: m.name.into(),
            keys,
            grid_keys: m.cols * m.rows,
            cols: m.cols,
            rows: m.rows,
            image_size: env_num("OPENDECK_SIZE").unwrap_or(m.image),
            dials: 0,
            touch: None,
            screen: None,
            experimental: true,
        };
        let rotation = env_num("OPENDECK_ROT").map(|r| r as u16).unwrap_or(m.rotation);
        let d = Self { dev, info, state: vec![false; keys], cols: m.cols, rows: m.rows, rotation, rtl: m.rtl_columns, release_pending: false };
        let _ = d.dev.write(&command(b"DIS", &[]));
        d
    }
}

impl Deck for MiraboxDeck {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }
    fn set_brightness(&mut self, percent: u8) -> Result<()> {
        self.dev.write(&brightness_packet(percent))?;
        Ok(())
    }
    fn set_key_image(&mut self, key: usize, img: &RgbImage) -> Result<()> {
        let s = self.info.image_size;
        let img = rotate(&imageops::resize(img, s, s, imageops::FilterType::Triangle), self.rotation);
        let jpeg = crate::render::encode_jpeg(&img, 90)?;
        let slot = slot_for(key, self.cols, self.rows, self.rtl);
        self.dev.write(&image_header(slot as u8 + 1, jpeg.len()))?;
        for p in data_packets(&jpeg) {
            self.dev.write(&p)?;
        }
        Ok(())
    }
    fn set_raw_slot_image(&mut self, slot: usize, img: &RgbImage, size: u32, rotation: u16) -> Result<()> {
        let img = rotate(&imageops::resize(img, size, size, imageops::FilterType::Triangle), rotation);
        let jpeg = crate::render::encode_jpeg(&img, 90)?;
        self.dev.write(&image_header(slot as u8 + 1, jpeg.len()))?;
        for p in data_packets(&jpeg) {
            self.dev.write(&p)?;
        }
        Ok(())
    }
    fn clear(&mut self) -> Result<()> {
        // CLE with key 0xFF = all keys (protocol v1: no STP needed).
        self.dev.write(&command(b"CLE", &[0, 0, 0, 0xff]))?;
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.dev.write(&command(b"STP", &[]))?;
        Ok(())
    }
    fn read_input(&mut self, timeout_ms: i32) -> Result<Option<Input>> {
        if self.release_pending {
            self.release_pending = false;
            self.state.iter_mut().for_each(|k| *k = false);
            return Ok(Some(Input::Keys(self.state.clone())));
        }
        let mut buf = [0u8; 512];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        if n == 0 {
            return Ok(None);
        }
        if let Some(slot) = parse_input(&buf[..n], self.info.keys) {
            let k = logical_for(slot, self.cols, self.rows, self.rtl);
            self.state[k] = true;
            self.release_pending = true;
            return Ok(Some(Input::Keys(self.state.clone())));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_layout() {
        let p = brightness_packet(50);
        assert_eq!(p.len(), 513);
        assert_eq!(&p[1..4], b"CRT");
        assert_eq!(&p[6..9], b"LIG");
        assert_eq!(p[11], 50);
    }
    #[test]
    fn header_and_data() {
        let h = image_header(2, 0x1234);
        assert_eq!(&h[6..9], b"BAT");
        assert_eq!(&h[11..14], &[0x12, 0x34, 2]);
        assert_eq!(data_packets(&vec![1u8; 1100]).len(), 3);
    }
    #[test]
    fn column_mapping_matches_photo() {
        // HSV293S: label 13 (slot 12) is top-left, label 1 (slot 0) top-right, 3 bottom-right.
        assert_eq!(slot_for(0, 5, 3, true), 12);
        assert_eq!(slot_for(4, 5, 3, true), 0);
        assert_eq!(slot_for(14, 5, 3, true), 2);
        for i in 0..15 {
            assert_eq!(logical_for(slot_for(i, 5, 3, true), 5, 3, true), i);
        }
        assert_eq!(slot_for(7, 5, 3, false), 7);
        // side strip (extras) is identity-mapped
        assert_eq!(slot_for(15, 5, 3, true), 15);
        assert_eq!(logical_for(17, 5, 3, true), 17);
    }
    #[test]
    fn input() {
        let mut b = [0u8; 16];
        b[..3].copy_from_slice(b"ACK");
        b[9] = 3;
        assert_eq!(parse_input(&b, 15), Some(2));
        b[9] = 18; // strip slot 17 is valid with 18 slots
        assert_eq!(parse_input(&b, 18), Some(17));
        b[9] = 19;
        assert_eq!(parse_input(&b, 18), None);
        b[9] = 3;
        b[0] = 0; // missing ACK prefix
        assert_eq!(parse_input(&b, 15), None);
    }
}
