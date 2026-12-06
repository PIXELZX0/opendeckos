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
