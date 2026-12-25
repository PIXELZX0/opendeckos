//! Elgato Stream Deck family. Protocol facts follow the public python-elgato-streamdeck library.
use super::{Deck, DeviceInfo};
use anyhow::Result;
use hidapi::HidDevice;
use image::{imageops, RgbImage};
use std::collections::VecDeque;

pub const VID: u16 = 0x0fd9;

/// Wire protocol family.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Proto {
    /// First 15-key model: BMP, 8191-byte reports, keys numbered right-to-left.
    Original,
    /// Mini: BMP, 1024-byte reports.
    Mini,
    /// JPEG devices (V2, MK.2, XL, Neo).
    V2,
    /// JPEG devices with typed input reports for dials/touch (+, + XL, Studio).
    Plus,
    /// Foot switches, no display.
    Pedal,
}

/// How a key or LCD picture has to be turned before sending.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Turn {
    None,
    Half,
    /// 90 degrees counter-clockwise.
    Ccw,
    /// 90 degrees counter-clockwise, then mirrored top-to-bottom.
    CcwFlip,
}

#[derive(Debug)]
pub struct Model {
    pub pid: u16,
    pub name: &'static str,
    pub proto: Proto,
    pub cols: usize,
    pub rows: usize,
    /// Touch points without their own display (Neo).
    pub touch_keys: usize,
    /// Key picture width; also the square the face is rendered at.
    pub image: u32,
    /// Key picture height (differs from `image` only on the Studio).
    pub height: u32,
    pub turn: Turn,
    pub dials: usize,
    pub touch: Option<(u32, u32)>,
    pub screen: Option<(u32, u32)>,
}

const BASE: Model = Model {
    pid: 0,
    name: "",
    proto: Proto::V2,
    cols: 5,
    rows: 3,
    touch_keys: 0,
    image: 72,
    height: 72,
    turn: Turn::Half,
    dials: 0,
    touch: None,
    screen: None,
};
const MINI: Model = Model { proto: Proto::Mini, cols: 3, rows: 2, image: 80, height: 80, turn: Turn::CcwFlip, ..BASE };
const XL: Model = Model { cols: 8, rows: 4, image: 96, height: 96, ..BASE };

pub const MODELS: &[Model] = &[
    Model { pid: 0x0060, name: "Stream Deck (Original)", proto: Proto::Original, ..BASE },
    Model { pid: 0x006d, name: "Stream Deck (V2)", ..BASE },
    Model { pid: 0x0080, name: "Stream Deck MK.2", ..BASE },
    Model { pid: 0x00a5, name: "Stream Deck MK.2 (Scissor)", ..BASE },
    Model { pid: 0x00b9, name: "Stream Deck MK.2 (Module)", ..BASE },
    Model { pid: 0x0063, name: "Stream Deck Mini", ..MINI },
    Model { pid: 0x0090, name: "Stream Deck Mini MK.2", ..MINI },
    Model { pid: 0x00b3, name: "Stream Deck Mini (Discord)", ..MINI },
    Model { pid: 0x00b8, name: "Stream Deck Mini (Module)", ..MINI },
    Model { pid: 0x006c, name: "Stream Deck XL", ..XL },
    Model { pid: 0x008f, name: "Stream Deck XL (V2)", ..XL },
    Model { pid: 0x00ba, name: "Stream Deck XL (Module)", ..XL },
    Model { pid: 0x009a, name: "Stream Deck Neo", cols: 4, rows: 2, touch_keys: 2, image: 96, height: 96, screen: Some((248, 58)), ..BASE },
    Model { pid: 0x0086, name: "Stream Deck Pedal", proto: Proto::Pedal, cols: 3, rows: 1, ..BASE },
    Model { pid: 0x0084, name: "Stream Deck +", proto: Proto::Plus, cols: 4, rows: 2, image: 120, height: 120, turn: Turn::None, dials: 4, touch: Some((800, 100)), ..BASE },
    Model { pid: 0x00c6, name: "Stream Deck + XL", proto: Proto::Plus, cols: 9, rows: 4, image: 112, height: 112, turn: Turn::Ccw, dials: 6, touch: Some((1200, 100)), ..BASE },
    Model { pid: 0x00aa, name: "Stream Deck Studio", proto: Proto::Plus, cols: 16, rows: 2, image: 80, height: 120, turn: Turn::None, dials: 2, ..BASE },
];

pub fn model(vid: u16, pid: u16) -> Option<&'static Model> {
    if vid != VID {
        return None;
    }
    MODELS.iter().find(|m| m.pid == pid)
}

fn turned(img: RgbImage, turn: Turn) -> RgbImage {
    match turn {
        Turn::None => img,
        Turn::Half => imageops::rotate180(&img),
        Turn::Ccw => imageops::rotate270(&img),
        Turn::CcwFlip => imageops::flip_vertical(&imageops::rotate270(&img)),
    }
}

/// The Original numbers each row right-to-left (the mapping is its own inverse).
fn mirror(key: usize, cols: usize) -> usize {
    key - key % cols + (cols - 1 - key % cols)
}

/// BMP image reports of the Original (two halves, 1-based pages) and the Mini.
pub fn bmp_packets(proto: Proto, key: u8, bmp: &[u8]) -> Vec<Vec<u8>> {
    let (len, chunk, first) = match proto {
        Proto::Original => (8191, bmp.len().div_ceil(2), 1),
        _ => (1024, 1024 - 16, 0),
    };
    let pages = bmp.len().div_ceil(chunk);
    bmp.chunks(chunk)
        .enumerate()
        .map(|(page, data)| {
            let mut p = vec![0u8; len];
            p[..6].copy_from_slice(&[0x02, 0x01, (page + first) as u8, 0, (page + 1 == pages) as u8, key + 1]);
            p[16..16 + data.len()].copy_from_slice(data);
            p
        })
        .collect()
}

/// Image reports for the Neo's info screen.
pub fn screen_packets(jpeg: &[u8]) -> Vec<Vec<u8>> {
    let mut packets = image_packets(0, jpeg);
    for p in &mut packets {
        p[1] = 0x0b;
    }
    packets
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

const LCD_HEADER: usize = 16;

/// Output reports that draw a JPEG covering a `w` x `h` region at (0, 0) of the touch strip.
pub fn touch_packets(w: u16, h: u16, jpeg: &[u8]) -> Vec<Vec<u8>> {
    let cap = PACKET - LCD_HEADER;
    let pages = jpeg.len().div_ceil(cap).max(1);
    (0..pages)
        .map(|page| {
            let chunk = &jpeg[(page * cap).min(jpeg.len())..((page + 1) * cap).min(jpeg.len())];
            let mut p = vec![0u8; PACKET];
            p[0] = 0x02;
            p[1] = 0x0c;
            // Bytes 2..6 are the x/y position, left at zero.
            p[6..8].copy_from_slice(&w.to_le_bytes());
            p[8..10].copy_from_slice(&h.to_le_bytes());
            p[10] = (page + 1 == pages) as u8;
            p[11..13].copy_from_slice(&(page as u16).to_le_bytes());
            p[13..15].copy_from_slice(&(chunk.len() as u16).to_le_bytes());
            p[LCD_HEADER..LCD_HEADER + chunk.len()].copy_from_slice(chunk);
            p
        })
        .collect()
}

/// One input report of a + family deck.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    Keys(Vec<bool>),
    DialPress(Vec<bool>),
    /// Detents per dial (positive = clockwise).
    DialTurn(Vec<i8>),
    Tap { x: u16 },
    Swipe { from_x: u16, to_x: u16 },
}

/// Turns reports into the key states the host understands: grid keys, touch points, then
/// [turn left, press, turn right] per dial. Turns and taps become short presses.
#[derive(Default)]
pub struct Keys {
    state: Vec<bool>,
    queue: VecDeque<Vec<bool>>,
    swipe: Option<isize>,
}

impl Keys {
    // Horizontal travel (px) before a drag counts as a page swipe.
    const SWIPE: i32 = 100;

    pub fn new(keys: usize) -> Self {
        Keys { state: vec![false; keys], ..Default::default() }
    }

    fn pulse(&mut self, key: usize) {
        let mut down = self.state.clone();
        down[key] = true;
        self.queue.push_back(down);
        self.queue.push_back(self.state.clone());
    }

    fn set(&mut self, from: usize, step: usize, now: &[bool]) {
        for (n, down) in now.iter().enumerate() {
            self.state[from + n * step] = *down;
        }
        self.queue.push_back(self.state.clone());
    }

    /// `dial0` is the index of the first dial's "turn left" key; `width` the touch strip's.
    pub fn feed(&mut self, input: Input, dial0: usize, dials: usize, width: u32) {
        match input {
            Input::Keys(now) => self.set(0, 1, &now),
            Input::DialPress(now) => self.set(dial0 + 1, 3, &now),
            Input::DialTurn(ticks) => {
                for (d, t) in ticks.into_iter().enumerate() {
                    // A fast spin must not spawn an unbounded burst of actions.
                    for _ in 0..t.unsigned_abs().min(8) {
                        self.pulse(dial0 + d * 3 + if t < 0 { 0 } else { 2 });
                    }
                }
            }
            Input::Tap { x } if dials > 0 && width > 0 => {
                let d = (x as usize * dials / width as usize).min(dials - 1);
                self.pulse(dial0 + d * 3 + 1);
            }
            Input::Tap { .. } => {}
            // Swipe left shows the next page, like a phone.
            Input::Swipe { from_x, to_x } => match to_x as i32 - from_x as i32 {
                dx if dx <= -Self::SWIPE => self.swipe = Some(1),
                dx if dx >= Self::SWIPE => self.swipe = Some(-1),
                _ => {}
            },
        }
    }
}

/// Decks with an LCD strip above the dials, by profile name (works while unplugged).
pub fn has_touch_strip(name: &str) -> bool {
    MODELS.iter().any(|m| m.touch.is_some() && name.ends_with(m.name))
}

/// Decks whose extra keys are bare touch points (Neo).
pub fn has_touch_points(name: &str) -> bool {
    MODELS.iter().any(|m| m.touch_keys > 0 && name.ends_with(m.name))
}

/// + family input report 0x01: byte 1 selects keys (0), touch strip (2) or dials (3).
pub fn parse_plus_input(buf: &[u8], keys: usize, dials: usize) -> Option<Input> {
    if buf.len() < 5 || buf[0] != 0x01 {
        return None;
    }
    let x = |at: usize| buf.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    match (buf[1], buf[4]) {
        (0x00, _) => Some(Input::Keys(buf.get(4..4 + keys)?.iter().map(|b| *b != 0).collect())),
        (0x02, 1 | 2) => Some(Input::Tap { x: x(6)? }),
        (0x02, 3) => Some(Input::Swipe { from_x: x(6)?, to_x: x(10)? }),
        (0x03, 0) => Some(Input::DialPress(buf.get(5..5 + dials)?.iter().map(|b| *b != 0).collect())),
        (0x03, 1) => Some(Input::DialTurn(buf.get(5..5 + dials)?.iter().map(|b| *b as i8).collect())),
        _ => None,
    }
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
    model: &'static Model,
    keys: Keys,
}

impl ElgatoDeck {
    pub fn new(dev: HidDevice, m: &'static Model) -> Self {
        let grid = m.cols * m.rows;
        let info = DeviceInfo {
            vendor: "Elgato",
            name: m.name.into(),
            keys: grid + m.touch_keys + m.dials * 3,
            grid_keys: grid,
            cols: m.cols,
            rows: m.rows,
            image_size: m.image,
            dials: m.dials,
            // Implemented from protocol documentation only; no Elgato hardware to test with.
            experimental: true,
            lcd: None,
        };
        let keys = Keys::new(info.keys);
        Self { dev, info, model: m, keys }
    }

    fn send(&mut self, packets: Vec<Vec<u8>>) -> Result<()> {
        for p in packets {
            self.dev.write(&p)?;
        }
        Ok(())
    }
}

impl Deck for ElgatoDeck {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn set_brightness(&mut self, percent: u8) -> Result<()> {
        match self.model.proto {
            Proto::Pedal => {}
            Proto::Original | Proto::Mini => {
                let mut r = [0u8; 17];
                r[..6].copy_from_slice(&[0x05, 0x55, 0xaa, 0xd1, 0x01, percent.min(100)]);
                self.dev.send_feature_report(&r)?;
            }
            Proto::V2 | Proto::Plus => self.dev.send_feature_report(&brightness_report(percent))?,
        }
        Ok(())
    }

    fn set_key_image(&mut self, key: usize, img: &RgbImage) -> Result<()> {
        let m = self.model;
        if m.proto == Proto::Pedal {
            return Ok(());
        }
        if key >= self.info.grid_keys {
            // Dial keys have no display of their own.
            if key >= self.info.grid_keys + m.touch_keys {
                return Ok(());
            }
            // A touch point only has a colour; take the face's background.
            let c = img.get_pixel(0, 0).0;
            let mut r = [0u8; 32];
            r[..6].copy_from_slice(&[0x03, 0x06, key as u8, c[0], c[1], c[2]]);
            self.dev.send_feature_report(&r)?;
            return Ok(());
        }
        let face = imageops::resize(img, m.image, m.image, imageops::FilterType::Triangle);
        // Letterbox when the key is taller than the face (Studio).
        let mut full = RgbImage::new(m.image, m.height);
        imageops::replace(&mut full, &face, 0, ((m.height - m.image) / 2) as i64);
        let full = turned(full, m.turn);
        let packets = match m.proto {
            Proto::Original | Proto::Mini => {
                let mut bmp = Vec::new();
                full.write_to(&mut std::io::Cursor::new(&mut bmp), image::ImageFormat::Bmp)?;
                let key = if m.proto == Proto::Original { mirror(key, m.cols) } else { key };
                bmp_packets(m.proto, key as u8, &bmp)
            }
            _ => image_packets(key as u8, &crate::render::encode_jpeg(&full, 90)?),
        };
        self.send(packets)
    }

    fn touch_size(&self) -> Option<(u32, u32)> {
        self.model.touch
    }

    fn screen_size(&self) -> Option<(u32, u32)> {
        self.model.screen
    }

    fn page_keys(&self) -> Option<[usize; 2]> {
        let grid = self.info.grid_keys;
        (self.model.touch_keys == 2).then_some([grid, grid + 1])
    }

    fn take_swipe(&mut self) -> Option<isize> {
        self.keys.swipe.take()
    }

    fn set_touch_image(&mut self, img: &RgbImage) -> Result<()> {
        let Some((w, h)) = self.model.touch else { return Ok(()) };
        // The + XL takes the strip turned on its side, so width and height swap too.
        let img = turned(imageops::resize(img, w, h, imageops::FilterType::Triangle), self.model.turn);
        let jpeg = crate::render::encode_jpeg(&img, 90)?;
        self.send(touch_packets(img.width() as u16, img.height() as u16, &jpeg))
    }

    fn set_screen_image(&mut self, img: &RgbImage) -> Result<()> {
        let Some((w, h)) = self.model.screen else { return Ok(()) };
        let img = turned(imageops::resize(img, w, h, imageops::FilterType::Triangle), self.model.turn);
        self.send(screen_packets(&crate::render::encode_jpeg(&img, 90)?))
    }

    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>> {
        if let Some(states) = self.keys.queue.pop_front() {
            return Ok(Some(states));
        }
        let mut buf = [0u8; 64];
        let n = self.dev.read_timeout(&mut buf, timeout_ms)?;
        if n == 0 {
            return Ok(None);
        }
        let (buf, grid) = (&buf[..n], self.info.grid_keys);
        Ok(match self.model.proto {
            Proto::Plus => {
                if let Some(input) = parse_plus_input(buf, grid, self.info.dials) {
                    let width = self.model.touch.map_or(0, |t| t.0);
                    self.keys.feed(input, grid + self.model.touch_keys, self.info.dials, width);
                }
                self.keys.queue.pop_front()
            }
            Proto::Original | Proto::Mini => parse_bmp_input(buf, self.model),
            Proto::V2 | Proto::Pedal => parse_input(buf, self.info.keys),
        })
    }
}

/// Original/Mini report: ID 0x01 followed by one byte per key.
pub fn parse_bmp_input(buf: &[u8], m: &Model) -> Option<Vec<bool>> {
    let keys = m.cols * m.rows;
    if buf.len() < 1 + keys || buf[0] != 0x01 {
        return None;
    }
    Some((0..keys).map(|k| buf[1 + if m.proto == Proto::Original { mirror(k, m.cols) } else { k }] != 0).collect())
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
    #[test]
    fn plus_input() {
        let report = |bytes: &[u8]| {
            let mut b = [0u8; 14];
            b[0] = 1;
            b[1..1 + bytes.len()].copy_from_slice(bytes);
            parse_plus_input(&b, 8, 4)
        };
        let Some(Input::Keys(k)) = report(&[0, 8, 0, 0, 1]) else { panic!() };
        assert!(k.len() == 8 && k[1] && !k[0]);
        assert_eq!(report(&[3, 5, 0, 0, 0, 1]), Some(Input::DialPress(vec![false, true, false, false])));
        assert_eq!(report(&[3, 5, 0, 1, 2, 0, 0xff]), Some(Input::DialTurn(vec![2, 0, -1, 0])));
        // x = 0x0258 = 600
        assert_eq!(report(&[2, 14, 0, 1, 0, 0x58, 0x02]), Some(Input::Tap { x: 600 }));
        assert_eq!(report(&[2, 14, 0, 3, 0, 100, 0, 0, 0, 0x2c, 0x01]), Some(Input::Swipe { from_x: 100, to_x: 300 }));
        assert_eq!(report(&[9, 0, 0, 0]), None);
    }
    #[test]
    fn touch_paginates() {
        let p = touch_packets(800, 100, &vec![7u8; 2500]);
        assert_eq!(p.len(), 3);
        assert!(p.iter().all(|x| x.len() == 1024));
        assert_eq!(&p[0][..11], &[2, 0x0c, 0, 0, 0, 0, 0x20, 0x03, 100, 0, 0]);
        assert_eq!((p[2][10], p[2][11]), (1, 2));
        let len: usize = p.iter().map(|q| u16::from_le_bytes([q[13], q[14]]) as usize).sum();
        assert_eq!(len, 2500);
    }
    #[test]
    fn original_and_mini() {
        let original = model(VID, 0x0060).unwrap();
        // 72x72 24-bit BMP = 54 byte header + pixels, sent as two halves.
        let p = bmp_packets(Proto::Original, 4, &vec![1u8; 54 + 72 * 72 * 3]);
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|x| x.len() == 8191));
        assert_eq!(&p[0][..6], &[2, 1, 1, 0, 0, 5]);
        assert_eq!(&p[1][..6], &[2, 1, 2, 0, 1, 5]);
        let p = bmp_packets(Proto::Mini, 0, &vec![1u8; 2000]);
        assert_eq!((p.len(), p[0].len(), p[0][2], p[1][4]), (2, 1024, 0, 1));
        // Hardware key 4 (top right) is logical key 4 only after mirroring: wire index 0.
        let mut b = [0u8; 16];
        (b[0], b[1]) = (1, 1);
        assert!(parse_bmp_input(&b, original).unwrap()[4]);
    }
    #[test]
    fn model_table_is_consistent() {
        for m in MODELS {
            assert!(m.cols * m.rows + m.touch_keys <= 64 && m.height >= m.image, "{}", m.name);
            assert_eq!(m.proto == Proto::Plus, m.dials > 0, "{}", m.name);
            assert_eq!(MODELS.iter().filter(|o| o.pid == m.pid).count(), 1);
        }
    }
    #[test]
    fn dials_become_keys() {
        // 8 grid keys, 4 dials: dial d owns keys 8+3d .. 8+3d+2.
        let mut k = Keys::new(20);
        let pressed = |q: &mut Keys| q.queue.drain(..).map(|s| s.iter().enumerate().filter(|(_, d)| **d).map(|(i, _)| i).collect::<Vec<_>>()).collect::<Vec<_>>();
        k.feed(Input::DialTurn(vec![0, -2, 1, 0]), 8, 4, 800);
        assert_eq!(pressed(&mut k), [vec![11], vec![], vec![11], vec![], vec![16], vec![]]);
        k.feed(Input::DialPress(vec![false, false, false, true]), 8, 4, 800);
        assert_eq!(pressed(&mut k), [vec![18]]);
        k.feed(Input::DialPress(vec![false; 4]), 8, 4, 800);
        k.queue.clear();
        k.feed(Input::Tap { x: 799 }, 8, 4, 800);
        assert_eq!(pressed(&mut k), [vec![18], vec![]]);
        k.feed(Input::Swipe { from_x: 400, to_x: 100 }, 8, 4, 800);
        assert_eq!(k.swipe, Some(1));
        assert!(has_touch_strip("Elgato Stream Deck +") && !has_touch_strip("Elgato Stream Deck XL"));
    }
}
