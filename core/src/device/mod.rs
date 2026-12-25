pub mod elgato;
pub mod mirabox;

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
    /// Rotary dials (Stream Deck +).
    pub dials: usize,
    /// Touch strip LCD size in pixels, if the device has one.
    pub touch: Option<(u32, u32)>,
    /// Small status screen next to the touch points (Neo).
    pub screen: Option<(u32, u32)>,
    /// True when the driver has not been verified on real hardware.
    pub experimental: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// Pressed state of every key.
    Keys(Vec<bool>),
    /// Pressed state of every dial.
    DialPress(Vec<bool>),
    /// Detents turned per dial since the last report (positive = clockwise).
    DialTurn(Vec<i8>),
    /// Short or long touch on the touch strip.
    Tap { x: u16 },
    /// Drag across the touch strip.
    Swipe { from_x: u16, to_x: u16 },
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
    /// Draw the whole touch strip. Default: no-op for devices without one.
    fn set_touch_image(&mut self, _img: &RgbImage) -> Result<()> {
        Ok(())
    }
    /// Draw the status screen. Default: no-op.
    fn set_screen_image(&mut self, _img: &RgbImage) -> Result<()> {
        Ok(())
    }
    /// Returns the next input event, or None on timeout.
    fn read_input(&mut self, timeout_ms: i32) -> Result<Option<Input>>;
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
    None
}
