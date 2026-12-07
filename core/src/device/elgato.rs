//! Elgato Stream Deck (HID "V2" protocol: Original V2/MK.2, XL, XL V2).
use super::{Deck, DeviceInfo};
use anyhow::Result;
use hidapi::HidDevice;
use image::{imageops, RgbImage};

pub const VID: u16 = 0x0fd9;

pub struct Model {
    pub pid: u16,
    pub name: &'static str,
    pub cols: usize,
    pub rows: usize,
    pub image: u32,
}

pub const MODELS: &[Model] = &[
    Model { pid: 0x006d, name: "Stream Deck (V2)", cols: 5, rows: 3, image: 72 },
    Model { pid: 0x0080, name: "Stream Deck MK.2", cols: 5, rows: 3, image: 72 },
    Model { pid: 0x00a5, name: "Stream Deck MK.2 (Scissor)", cols: 5, rows: 3, image: 72 },
    Model { pid: 0x006c, name: "Stream Deck XL", cols: 8, rows: 4, image: 96 },
    Model { pid: 0x008f, name: "Stream Deck XL (V2)", cols: 8, rows: 4, image: 96 },
];

pub fn model(vid: u16, pid: u16) -> Option<&'static Model> {
    if vid != VID {
        return None;
    }
    MODELS.iter().find(|m| m.pid == pid)
}

const PACKET: usize = 1024;
const HEADER: usize = 8;

/// Split a JPEG into the 1024-byte output reports the device expects.
pub fn image_packets(key: u8, jpeg: &[u8]) -> Vec<Vec<u8>> {
    let cap = PACKET - HEADER;
    let pages = jpeg.len().div_ceil(cap).max(1);
    (0..pages)
        .map(|page| {
            let chunk = &jpeg[(page * cap).min(jpeg.len())..((page + 1) * cap).min(jpeg.len())];
            let mut p = vec![0u8; PACKET];
            p[0] = 0x02;
            p[1] = 0x07;
            p[2] = key;
            p[3] = (page + 1 == pages) as u8;
            p[4] = chunk.len() as u8;
            p[5] = (chunk.len() >> 8) as u8;
            p[6] = page as u8;
            p[7] = (page >> 8) as u8;
            p[HEADER..HEADER + chunk.len()].copy_from_slice(chunk);
            p
        })
        .collect()
}

pub fn brightness_report(percent: u8) -> [u8; 32] {
    let mut r = [0u8; 32];
    r[0] = 0x03;
    r[1] = 0x08;
    r[2] = percent.min(100);
    r
}

/// Key states start at byte 4 of input report 0x01.
pub fn parse_input(buf: &[u8], keys: usize) -> Option<Vec<bool>> {
    if buf.len() < 4 + keys || buf[0] != 0x01 {
        return None;
    }
    Some(buf[4..4 + keys].iter().map(|b| *b != 0).collect())
}

pub struct ElgatoDeck {
    dev: HidDevice,
    info: DeviceInfo,
}

impl ElgatoDeck {
    pub fn new(dev: HidDevice, m: &Model) -> Self {
        let info = DeviceInfo {
            vendor: "Elgato",
            name: m.name.into(),
            keys: m.cols * m.rows,
            grid_keys: m.cols * m.rows,
            cols: m.cols,
            rows: m.rows,
            image_size: m.image,
            dials: 0,
            experimental: false,
            lcd: None,
        };
        Self { dev, info }
    }
}

impl Deck for ElgatoDeck {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn set_brightness(&mut self, percent: u8) -> Result<()> {
        self.dev.send_feature_report(&brightness_report(percent))?;
        Ok(())
    }

    fn set_key_image(&mut self, key: usize, img: &RgbImage) -> Result<()> {
        // V2 devices expect JPEG rotated 180 degrees.
        let s = self.info.image_size;
        let img = imageops::rotate180(&imageops::resize(img, s, s, imageops::FilterType::Triangle));
        let jpeg = crate::render::encode_jpeg(&img, 90)?;
        for p in image_packets(key as u8, &jpeg) {
            self.dev.write(&p)?;
        }
        Ok(())
    }

    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>> {
        let mut buf = [0u8; 64];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        Ok(if n == 0 { None } else { parse_input(&buf[..n], self.info.keys) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packets_paginate() {
        let data = vec![7u8; 2500];
        let p = image_packets(3, &data);
        assert_eq!(p.len(), 3);
        assert!(p.iter().all(|x| x.len() == 1024));
        assert_eq!(&p[0][..4], &[0x02, 0x07, 3, 0]);
        assert_eq!(p[2][3], 1);
        assert_eq!(p[1][6], 1);
        let len = |q: &Vec<u8>| q[4] as usize | (q[5] as usize) << 8;
        assert_eq!(len(&p[0]) + len(&p[1]) + len(&p[2]), 2500);
    }
    #[test]
    fn input_parse() {
        let mut b = vec![0u8; 19];
        b[0] = 1;
        b[4 + 2] = 1;
        let k = parse_input(&b, 15).unwrap();
        assert!(k[2] && !k[0]);
        assert!(parse_input(&[2, 0, 0, 0], 1).is_none());
    }
    #[test]
    fn brightness() {
        assert_eq!(&brightness_report(150)[..3], &[3, 8, 100]);
    }
    #[test]
    fn lookup() {
        assert!(model(VID, 0x0080).is_some());
        assert!(model(0x1234, 0x0080).is_none());
    }
}
