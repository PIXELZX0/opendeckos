use crate::profile::KeyCfg;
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
    let size = img.width() as f32;
    let mut px = size / 4.0;
    let mut lines;
    loop {
        lines = wrap(fonts, text, px, size * 0.9);
        let h = lines.len() as f32 * px * 1.2;
        if (h <= size * 0.9 || px <= 9.0) || lines.is_empty() {
            break;
        }
        px -= 1.0;
    }
    let line_h = px * 1.2;
    let mut y = (size - lines.len() as f32 * line_h) / 2.0;
    for line in lines {
        let w: f32 = line.chars().map(|c| font_for(fonts, c).metrics(c, px).advance_width).sum();
        let mut x = (size - w) / 2.0;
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
                        for (c, f) in px_ref.0.iter_mut().zip(fg) {
                            *c = (*c as f32 * (1.0 - a) + f as f32 * a) as u8;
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

/// Render a key face. Text uses an 8x8 bitmap font (ASCII only; other chars become '?').
pub fn render_key(cfg: Option<&KeyCfg>, size: u32) -> RgbImage {
    let Some(cfg) = cfg else { return RgbImage::from_pixel(size, size, Rgb([0, 0, 0])) };
    let mut img = RgbImage::from_pixel(size, size, Rgb(cfg.color));
    if let Some(path) = &cfg.icon {
        if let Ok(icon) = image::open(path) {
            let icon = icon.resize_to_fill(size, size, imageops::FilterType::Triangle).to_rgb8();
            imageops::replace(&mut img, &icon, 0, 0);
        }
    }
    let fg = if luma(cfg.color) > 140.0 { Rgb([0, 0, 0]) } else { Rgb([255, 255, 255]) };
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
        // Antialiased glyphs may peak below 255, so check for bright pixels, not pure white.
        assert!(img.pixels().filter(|p| p.0[0] > 128).count() > 20);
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
    fn jpeg_magic() {
        let j = encode_jpeg(&render_key(None, 72), 90).unwrap();
        assert_eq!(&j[..2], &[0xff, 0xd8]);
    }
}
