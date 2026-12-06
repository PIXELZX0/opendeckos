//! Mirabox / Ajazz-style decks ("CRT" command protocol).
//!
//! EXPERIMENTAL: the protocol follows community reverse-engineering notes and
//! has not been verified on real hardware by this project. Key numbering,
//! image orientation and USB IDs differ between models; adjust `MODELS`.
use super::{Deck, DeviceInfo};
use anyhow::Result;
use hidapi::HidDevice;
use image::{imageops, RgbImage};

pub struct Model {
    pub vid: u16,
    pub pid: u16,
    pub name: &'static str,
    pub cols: usize,
    pub rows: usize,
    pub image: u32,
}

/// Unverified USB IDs — add your device here after checking `opendeckd --list-hid`.
pub const MODELS: &[Model] = &[
    Model { vid: 0x5548, pid: 0x6670, name: "Mirabox HSV293S", cols: 5, rows: 3, image: 85 },
    Model { vid: 0x5548, pid: 0x6603, name: "Mirabox N3", cols: 3, rows: 2, image: 60 },
];

pub fn model(vid: u16, pid: u16) -> Option<&'static Model> {
    MODELS.iter().find(|m| m.vid == vid && m.pid == pid)
}

const PACKET: usize = 512;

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

/// Input report: byte 9 = 1-based key, byte 10 = pressed flag.
pub fn parse_input(buf: &[u8], keys: usize) -> Option<(usize, bool)> {
    if buf.len() < 11 {
        return None;
    }
    let k = buf[9] as usize;
    (1..=keys).contains(&k).then(|| (k - 1, buf[10] != 0))
}

pub struct MiraboxDeck {
    dev: HidDevice,
    info: DeviceInfo,
    state: Vec<bool>,
}

impl MiraboxDeck {
    pub fn new(dev: HidDevice, m: &Model) -> Self {
        let keys = m.cols * m.rows;
        let info = DeviceInfo {
            vendor: "Mirabox",
            name: m.name.into(),
            keys,
            cols: m.cols,
            rows: m.rows,
            image_size: m.image,
            experimental: true,
        };
        let d = Self { dev, info, state: vec![false; keys] };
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
        let img = imageops::rotate180(&imageops::resize(img, s, s, imageops::FilterType::Triangle));
        let jpeg = crate::render::encode_jpeg(&img, 90)?;
        self.dev.write(&image_header(key as u8 + 1, jpeg.len()))?;
        for p in data_packets(&jpeg) {
            self.dev.write(&p)?;
        }
        Ok(())
    }
    fn flush(&mut self) -> Result<()> {
        self.dev.write(&command(b"STP", &[]))?;
        Ok(())
    }
    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>> {
        let mut buf = [0u8; 64];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        if n == 0 {
            return Ok(None);
        }
        if let Some((k, down)) = parse_input(&buf[..n], self.info.keys) {
            self.state[k] = down;
            return Ok(Some(self.state.clone()));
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
    fn input() {
        let mut b = [0u8; 16];
        b[9] = 3;
        b[10] = 1;
        assert_eq!(parse_input(&b, 6), Some((2, true)));
        b[9] = 9;
        assert_eq!(parse_input(&b, 6), None);
    }
}
