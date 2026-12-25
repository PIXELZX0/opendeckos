use crate::profile::{DialCfg, KeyCfg};
use font8x8::{UnicodeFonts, BASIC_FONTS};
use image::{imageops, Rgb, RgbImage};
use std::sync::OnceLock;

/// Bundled Korean-capable fallback (NanumGothic, SIL OFL; see assets/fonts/OFL.txt).
const BUNDLED: &[u8] = include_bytes!("../assets/fonts/NanumGothic-Regular.ttf");

/// Fonts to draw with, in priority order: an installed system font (if any), then the bundled one.
fn fonts() -> &'static [fontdue::Font] {
    static FONTS: OnceLock<Vec<fontdue::Font>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut v = vec![];
        v.extend(system_font());
        if let Ok(f) = fontdue::Font::from_bytes(BUNDLED, fontdue::FontSettings::default()) {
            v.push(f);
        }
        v
    })
}

/// First font that actually has a glyph for `ch`.
fn font_for(fonts: &'static [fontdue::Font], ch: char) -> &'static fontdue::Font {
    fonts.iter().find(|f| f.lookup_glyph_index(ch) != 0).unwrap_or(&fonts[fonts.len() - 1])
}

/// First installed font from a CJK-capable preference list (Korean first).
fn system_font() -> Option<fontdue::Font> {
    {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        let wanted = [
            "Malgun Gothic", "Apple SD Gothic Neo", "Noto Sans CJK KR", "Noto Sans KR", "NanumGothic",
            "Noto Sans CJK JP", "Segoe UI", "Helvetica Neue", "DejaVu Sans", "Arial",
        ];
        for fam in wanted {
            let q = fontdb::Query { families: &[fontdb::Family::Name(fam)], ..Default::default() };
            if let Some(id) = db.query(&q) {
                let font = db.with_face_data(id, |data, idx| {
                    fontdue::Font::from_bytes(data, fontdue::FontSettings { collection_index: idx, ..Default::default() }).ok()
                });
                if let Some(Some(f)) = font {
                    return Some(f);
                }
            }
        }
        None
    }
}

/// Wrap text into lines no wider than `max_w` pixels at `px` size.
fn wrap(fonts: &'static [fontdue::Font], text: &str, px: f32, max_w: f32) -> Vec<String> {
    let mut lines = vec![];
    let mut cur = String::new();
    let mut w = 0.0;
    for ch in text.chars() {
        if ch == '\n' {
            lines.push(std::mem::take(&mut cur));
            w = 0.0;
            continue;
        }
        let adv = font_for(fonts, ch).metrics(ch, px).advance_width;
        if w + adv > max_w && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
            w = 0.0;
        }
        cur.push(ch);
        w += adv;
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn draw_vector_text(img: &mut RgbImage, fonts: &'static [fontdue::Font], text: &str, fg: [u8; 3]) {
    let (w_px, h_px) = (img.width() as f32, img.height() as f32);
    let mut px = w_px.min(h_px) / 4.0;
    let mut lines;
    loop {
        lines = wrap(fonts, text, px, w_px * 0.9);
        let h = lines.len() as f32 * px * 1.2;
        if (h <= h_px * 0.9 || px <= 9.0) || lines.is_empty() {
            break;
        }
        px -= 1.0;
    }
    let line_h = px * 1.2;
    let mut y = (h_px - lines.len() as f32 * line_h) / 2.0;
    for line in lines {
        let w: f32 = line.chars().map(|c| font_for(fonts, c).metrics(c, px).advance_width).sum();
        let mut x = (w_px - w) / 2.0;
        let baseline = y + px;
        for c in line.chars() {
            let (m, bitmap) = font_for(fonts, c).rasterize(c, px);
            let gx = (x + m.xmin as f32).round() as i32;
            let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
            for by in 0..m.height {
                for bx in 0..m.width {
                    let a = bitmap[by * m.width + bx] as f32 / 255.0;
                    let (tx, ty) = (gx + bx as i32, gy + by as i32);
                    if a > 0.0 && tx >= 0 && ty >= 0 && (tx as u32) < img.width() && (ty as u32) < img.height() {
                        let px_ref = img.get_pixel_mut(tx as u32, ty as u32);
                        for i in 0..3 {
                            px_ref.0[i] = (px_ref.0[i] as f32 * (1.0 - a) + fg[i] as f32 * a) as u8;
                        }
                    }
                }
            }
            x += m.advance_width;
        }
        y += line_h;
    }
}


fn luma(c: [u8; 3]) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

fn background(color: [u8; 3], icon: Option<&str>, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb(color));
    if let Some(Ok(icon)) = icon.map(image::open) {
        let icon = icon.resize_to_fill(w, h, imageops::FilterType::Triangle).to_rgb8();
        imageops::replace(&mut img, &icon, 0, 0);
    }
    img
}

fn foreground(color: [u8; 3]) -> Rgb<u8> {
    if luma(color) > 140.0 { Rgb([0, 0, 0]) } else { Rgb([255, 255, 255]) }
}

/// White text centred on black, for small status screens.
pub fn render_banner(text: &str, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let fonts = fonts();
    if !fonts.is_empty() {
        draw_vector_text(&mut img, fonts, text, [255, 255, 255]);
    }
    img
}

/// Render the touch strip: one equal segment per dial, black where unconfigured.
pub fn render_touch(dials: &[Option<&DialCfg>], w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::new(w, h);
    let seg = w / dials.len().max(1) as u32;
    for (i, d) in dials.iter().enumerate() {
        let Some(d) = d else { continue };
        let mut part = background(d.color, d.icon.as_deref(), seg, h);
        let fonts = fonts();
        if !fonts.is_empty() {
            draw_vector_text(&mut part, fonts, &d.label, foreground(d.color).0);
        }
        imageops::replace(&mut img, &part, (i as u32 * seg) as i64, 0);
    }
    img
}

/// Render a key face. Text uses an 8x8 bitmap font (ASCII only; other chars become '?').
pub fn render_key(cfg: Option<&KeyCfg>, size: u32) -> RgbImage {
    let Some(cfg) = cfg else { return RgbImage::from_pixel(size, size, Rgb([0, 0, 0])) };
    let mut img = background(cfg.color, cfg.icon.as_deref(), size, size);
    let fg = foreground(cfg.color);
    let fonts = fonts();
    if !fonts.is_empty() {
        draw_vector_text(&mut img, fonts, &cfg.label, fg.0);
        return img;
    }
    let scale = if cfg.label.chars().count() <= (size / 16) as usize { 2 } else { 1 };
    let cw = 8 * scale;
    let per_line = (size / cw).max(1) as usize;
    let chars: Vec<char> = cfg.label.chars().collect();
    let lines: Vec<&[char]> = chars.chunks(per_line).take((size / cw) as usize).collect();
    let total_h = lines.len() as u32 * cw;
    let mut y0 = size.saturating_sub(total_h) / 2;
    for line in lines {
        let x0 = size.saturating_sub(line.len() as u32 * cw) / 2;
        for (ci, ch) in line.iter().enumerate() {
            let glyph = BASIC_FONTS.get(if ch.is_ascii() { *ch } else { '?' }).unwrap_or([0; 8]);
            for (gy, row) in glyph.iter().enumerate() {
                for gx in 0..8u32 {
                    if row >> gx & 1 == 1 {
                        for dy in 0..scale {
                            for dx in 0..scale {
                                let (px, py) = (x0 + ci as u32 * cw + gx * scale + dx, y0 + gy as u32 * scale + dy);
                                if px < size && py < size {
                                    img.put_pixel(px, py, fg);
                                }
                            }
                        }
                    }
                }
            }
        }
        y0 += cw;
    }
    img
}

pub fn encode_jpeg(img: &RgbImage, quality: u8) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality).encode_image(img)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Action;
    #[test]
    fn renders_text_pixels() {
        let cfg = KeyCfg { index: 0, label: "Hi".into(), color: [0, 0, 0], icon: None, action: Action::None };
        let img = render_key(Some(&cfg), 72);
        assert_eq!(img.dimensions(), (72, 72));
        assert!(img.pixels().any(|p| p.0 == [255, 255, 255]));
    }
    #[test]
    fn korean_label_does_not_panic() {
        let cfg = KeyCfg { index: 0, label: "녹화 시작\nREC".into(), color: [10, 10, 10], icon: None, action: Action::None };
        assert_eq!(render_key(Some(&cfg), 96).dimensions(), (96, 96));
    }
    #[test]
    fn hangul_is_drawn_with_bundled_font() {
        // Must not depend on installed fonts: Hangul pixels must appear.
        let cfg = KeyCfg { index: 0, label: "한글".into(), color: [0, 0, 0], icon: None, action: Action::None };
        let img = render_key(Some(&cfg), 85);
        let lit = img.pixels().filter(|p| p.0[0] > 128).count();
        assert!(lit > 100, "only {lit} lit pixels");
        assert!(fonts().last().unwrap().lookup_glyph_index('한') != 0);
    }
    #[test]
    fn touch_strip_segments() {
        let d = DialCfg { index: 1, label: "Vol".into(), color: [200, 0, 0], icon: None, press: Action::None, left: Action::None, right: Action::None };
        let img = render_touch(&[None, Some(&d), None, None], 800, 100);
        assert_eq!(img.dimensions(), (800, 100));
        assert_eq!(img.get_pixel(100, 50).0, [0, 0, 0]);
        assert_eq!(img.get_pixel(205, 5).0, [200, 0, 0]);
        assert_eq!(img.get_pixel(405, 5).0, [0, 0, 0]);
    }
    #[test]
    fn jpeg_magic() {
        let j = encode_jpeg(&render_key(None, 72), 90).unwrap();
        assert_eq!(&j[..2], &[0xff, 0xd8]);
    }
}
