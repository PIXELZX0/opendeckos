pub mod au05;
pub mod elgato;
pub mod mirabox;
pub mod ulanzi;

use anyhow::Result;
use image::RgbImage;

#[derive(Debug, Clone, serde::Serialize)]
pub struct DeviceInfo {
    pub vendor: &'static str,
    pub name: String,
    /// Total addressable keys (grid + extras such as a side strip).
    pub keys: usize,
    /// Keys in the main cols x rows grid; keys >= grid_keys are extras.
    pub grid_keys: usize,
    pub cols: usize,
    pub rows: usize,
    /// Key image edge length in pixels.
    pub image_size: u32,
    /// Dials at the end of the extras, 3 logical keys each [turn left, press, turn right].
    pub dials: usize,
    /// True when the driver has not been verified on real hardware.
    pub experimental: bool,
    /// One LCD behind all keys (HSV293S): where the keys sit on it. None = separate key screens.
    pub lcd: Option<Lcd>,
}

/// A deck whose keys are windows onto one screen, in the upright view the user sees.
/// Grid key (c, r) is centred at (x0 + c*dx, y0 + r*dy); side keys continue as column `cols`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Lcd {
    pub w: u32,
    pub h: u32,
    pub x0: u32,
    pub y0: u32,
    pub dx: u32,
    pub dy: u32,
    /// Key picture edge on the screen.
    pub key: u32,
    /// Picture edge of the side keys (the column after the grid).
    pub side: u32,
}

impl Lcd {
    /// Key centres moved by `f` = [x, y, column spacing, row spacing, key picture edge]
    /// (see `Profile::lcd_fit`).
    pub fn fitted(mut self, f: [i32; 5]) -> Self {
        let add = |v: u32, d: i32| (v as i32 + d).max(0) as u32;
        (self.x0, self.y0, self.dx, self.dy) = (add(self.x0, f[0]), add(self.y0, f[1]), add(self.dx, f[2]), add(self.dy, f[3]));
        let max = self.w.min(self.h);
        (self.key, self.side) = (add(self.key, f[4]).clamp(8, max), add(self.side, f[4]).clamp(8, max));
        self
    }
    /// Top-left corner and edge of key `i`'s picture on the screen (grid keys, then side keys
    /// in the next column).
    pub fn key_rect(&self, i: usize, cols: usize, rows: usize) -> (u32, u32, u32) {
        let (c, r, e) = if i < cols * rows { (i % cols, i / cols, self.key) } else { (cols, i - cols * rows, self.side) };
        let (cx, cy) = (self.x0 + c as u32 * self.dx, self.y0 + r as u32 * self.dy);
        (cx.saturating_sub(e / 2).min(self.w - e), cy.saturating_sub(e / 2).min(self.h - e), e)
    }

    /// Dev override for calibrating on hardware: OPENDECK_LCD=x0,y0,dx,dy.
    pub fn with_env(mut self) -> Self {
        let v: Vec<u32> = std::env::var("OPENDECK_LCD").unwrap_or_default().split(',').filter_map(|n| n.trim().parse().ok()).collect();
        if let [x0, y0, dx, dy] = v[..] {
            (self.x0, self.y0, self.dx, self.dy) = (x0, y0, dx, dy);
        }
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

pub trait Deck: Send {
    fn info(&self) -> &DeviceInfo;
    fn set_brightness(&mut self, percent: u8) -> Result<()>;
    /// `key` is 0-based, left-to-right, top-to-bottom as seen by the user.
    fn set_key_image(&mut self, key: usize, img: &RgbImage) -> Result<()>;
    /// Blank every key (removes factory images). Default: no-op.
    fn clear(&mut self) -> Result<()> {
        Ok(())
    }
    /// Send an image to a raw hardware slot outside the key grid (side strip experiments).
    fn set_raw_slot_image(&mut self, _slot: usize, _img: &RgbImage, _size: u32, _rotation: u16) -> Result<()> {
        anyhow::bail!("not supported by this driver")
    }
    /// EXPERIMENTAL: write the full-screen picture (upright, `lcd` size) as the deck's boot logo.
    /// It goes to the deck's flash and stays after unplugging; write it rarely.
    fn set_logo(&mut self, _img: &RgbImage) -> Result<()> {
        anyhow::bail!("this deck has no full-screen background")
    }
    /// Battery of a wireless deck that reports it.
    fn battery(&self) -> Option<Battery> {
        None
    }
    /// Called after a batch of image updates.
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
    /// Returns the pressed state of every key, or None on timeout.
    fn read_keys(&mut self, timeout_ms: i32) -> Result<Option<Vec<bool>>>;
}

/// Try every known driver for a HID device.
pub fn open(api: &hidapi::HidApi, d: &hidapi::DeviceInfo) -> Option<Box<dyn Deck>> {
    if let Some(m) = elgato::model(d.vendor_id(), d.product_id()) {
        let dev = d.open_device(api).ok()?;
        return Some(Box::new(elgato::ElgatoDeck::new(dev, m)));
    }
    if let Some(m) = mirabox::model(d.vendor_id(), d.product_id()) {
        let dev = d.open_device(api).ok()?;
        return Some(Box::new(mirabox::MiraboxDeck::new(dev, m)));
    }
    if au05::matches(d.vendor_id(), d.product_id(), d.usage_page()) {
        let dev = d.open_device(api).ok()?;
        return Some(Box::new(au05::Au05Deck::new(dev)));
    }
    if ulanzi::matches(d.vendor_id(), d.product_id(), d.interface_number(), d.usage_page()) {
        let dev = d.open_device(api).ok()?;
        return Some(Box::new(ulanzi::UlanziDeck::new(dev)));
    }
    None
}
