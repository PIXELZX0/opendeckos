use crate::profile::KeyCfg;
use font8x8::{UnicodeFonts, BASIC_FONTS};
use image::{imageops, DynamicImage, Rgb, RgbImage};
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

/// Draw wrapped text centered horizontally; vertically centered, or near the bottom (titles over icons).
fn draw_vector_text(img: &mut RgbImage, fonts: &'static [fontdue::Font], text: &str, fg: [u8; 3], bottom: bool, offset: i32) {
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
    let block = lines.len() as f32 * line_h;
    let mut y = if bottom { size - block - size * 0.04 } else { (size - block) / 2.0 } + offset as f32;
    for line in lines {
        let w: f32 = line.chars().map(|c| font_for(fonts, c).metrics(c, px).advance_width).sum();
        let x = (size - w) / 2.0 + offset as f32;
        let baseline = y + px;
        draw_run(img, fonts, &line, x, baseline, px, fg);
        y += line_h;
    }
}

/// Draw one line of text starting at `x` on `baseline`.
fn draw_run(img: &mut RgbImage, fonts: &'static [fontdue::Font], line: &str, mut x: f32, baseline: f32, px: f32, fg: [u8; 3]) {
    for c in line.chars() {
        let (m, bitmap) = font_for(fonts, c).rasterize(c, px);
        let gx = (x + m.xmin as f32).round() as i32;
        let gy = (baseline - m.height as f32 - m.ymin as f32).round() as i32;
        for by in 0..m.height {
            for bx in 0..m.width {
                blend(img, gx + bx as i32, gy + by as i32, fg, bitmap[by * m.width + bx] as f32 / 255.0);
            }
        }
        x += m.advance_width;
    }
}

/// Paint `fg` over a pixel with opacity `a`; outside the picture nothing happens.
fn blend(img: &mut RgbImage, x: i32, y: i32, fg: [u8; 3], a: f32) {
    if a > 0.0 && x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        for (c, f) in img.get_pixel_mut(x as u32, y as u32).0.iter_mut().zip(fg) {
            *c = (*c as f32 * (1.0 - a) + f as f32 * a) as u8;
        }
    }
}

/// What a dial's part of the LCD strip shows.
pub struct DialFace<'a> {
    pub color: [u8; 3],
    /// Filled part of the level bar.
    pub accent: [u8; 3],
    pub icon: Option<&'a DynamicImage>,
    pub title: &'a str,
    pub value: &'a str,
    /// 0..=1; no bar without it.
    pub level: Option<f32>,
}

/// Icon on the left, title over value on the right, level bar along the bottom.
pub fn dial_face(f: &DialFace, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb(f.color));
    let (wf, hf) = (w as f32, h as f32);
    let fg = if luma(f.color) > 140.0 { [0, 0, 0] } else { [255, 255, 255] };
    let mix = |a: f32| [0, 1, 2].map(|i| (f.color[i] as f32 * (1.0 - a) + fg[i] as f32 * a) as u8);
    // Everything moves down to the middle when there is no bar.
    let top = if f.level.is_some() { 0.0 } else { hf * 0.11 };
    let edge = (hf * 0.7) as u32;
    if let Some(pic) = f.icon {
        let pic = pic.resize(edge, edge, imageops::FilterType::Triangle).to_rgba8();
        let (ox, oy) = ((edge - pic.width()) / 2, (edge - pic.height()) / 2 + (hf * 0.04 + top) as u32);
        for (x, y, p) in pic.enumerate_pixels() {
            blend(&mut img, (x + ox) as i32, (y + oy) as i32, [p.0[0], p.0[1], p.0[2]], p.0[3] as f32 / 255.0);
        }
    }
    let x = if f.icon.is_some() { hf * 0.7 } else { hf * 0.1 };
    let title = f.title.replace('\n', " ");
    if f.value.is_empty() {
        draw_fitted(&mut img, &title, x, hf * 0.47 + top, hf * 0.22, fg);
    } else {
        draw_fitted(&mut img, &title, x, hf * 0.27 + top, hf * 0.17, mix(0.7));
        draw_fitted(&mut img, f.value, x, hf * 0.62 + top, hf * 0.32, fg);
    }
    if let Some(level) = f.level {
        // A capsule: opacity from the distance to its centre line, so the ends are round and smooth.
        let (r, y, x0, x1) = (hf * 0.04, hf * 0.86, hf * 0.12, wf - hf * 0.12);
        let mut bar = |to: f32, c: [u8; 3]| {
            for py in (y - r - 1.0) as i32..=(y + r + 1.0) as i32 {
                for px in 0..w as i32 {
                    let (cx, cy) = (px as f32 + 0.5, py as f32 + 0.5);
                    let d = (cx - cx.clamp(x0, to)).hypot(cy - y);
                    blend(&mut img, px, py, c, (r + 0.5 - d).clamp(0.0, 1.0));
                }
            }
        };
        bar(x1, mix(0.22));
        if level > 0.0 {
            bar(x0 + (x1 - x0) * level.min(1.0), f.accent);
        }
    }
    img
}

/// The playing track: cover on the left (dimmed with a pause sign while paused), then the title on up to
/// two lines over a smaller line, normally the artist.
pub fn media_face(color: [u8; 3], cover: Option<&DynamicImage>, title: &str, small: &str, playing: bool, w: u32, h: u32) -> RgbImage {
    let mut img = RgbImage::from_pixel(w, h, Rgb(color));
    let hf = h as f32;
    let fg = if luma(color) > 140.0 { [0, 0, 0] } else { [255, 255, 255] };
    let (edge, pad) = ((hf * 0.76) as u32, (hf * 0.12) as u32);
    let mut x = hf * 0.1;
    if let Some(pic) = cover {
        let pic = pic.resize_to_fill(edge, edge, imageops::FilterType::Triangle).to_rgba8();
        for (px, py, p) in pic.enumerate_pixels() {
            let (tx, ty) = ((px + pad) as i32, (py + pad) as i32);
            blend(&mut img, tx, ty, [p.0[0], p.0[1], p.0[2]], p.0[3] as f32 / 255.0);
            if !playing {
                let (cx, cy) = ((px as f32 + 0.5) / edge as f32 - 0.5, (py as f32 + 0.5) / edge as f32 - 0.5);
                let sign = (0.05..0.14).contains(&cx.abs()) && cy.abs() < 0.17;
                blend(&mut img, tx, ty, if sign { [255; 3] } else { [0; 3] }, if sign { 1.0 } else { 0.55 });
            }
        }
        x = hf * 0.97;
    }
    let fonts = fonts();
    if fonts.is_empty() {
        return img;
    }
    let (px, small_px) = (hf * 0.18, hf * 0.145);
    let title = title.replace('\n', " ");
    let mut first = wrap(fonts, &title, px, w as f32 - x - hf * 0.06).into_iter().next().unwrap_or_default();
    let mut rest = title[first.len()..].to_string();
    // Break between words where the line has a space.
    if let Some(space) = first.rfind(' ').filter(|_| !rest.is_empty() && !rest.starts_with(' ')) {
        rest = title[space..].to_string();
        first.truncate(space);
    }
    let lines: Vec<&str> = [first.trim(), rest.trim()].into_iter().filter(|l| !l.is_empty()).collect();
    let gap = hf * 0.23;
    let small = small.replace('\n', " ");
    let block = gap * lines.len() as f32 + if small.is_empty() { 0.0 } else { gap * 0.9 };
    let mut y = (hf - block) / 2.0 + px;
    for l in lines {
        draw_cut(&mut img, l, x, y, px, fg);
        y += gap;
    }
    let dim = [0, 1, 2].map(|i| (color[i] as f32 * 0.35 + fg[i] as f32 * 0.65) as u8);
    draw_cut(&mut img, &small, x, y, small_px, dim);
    img
}

fn line_width(text: &str, px: f32) -> f32 {
    text.chars().map(|c| font_for(fonts(), c).metrics(c, px).advance_width).sum()
}

/// Space for a line that starts at `x`, up to a small margin at the right edge.
fn line_room(img: &RgbImage, x: f32) -> f32 {
    img.width() as f32 - x - img.height() as f32 * 0.06
}

/// One line from `x` to the right edge: shrunk a little when too long, then cut with "…".
fn draw_fitted(img: &mut RgbImage, text: &str, x: f32, baseline: f32, px: f32, fg: [u8; 3]) {
    if fonts().is_empty() {
        return;
    }
    let (max, full) = (line_room(img, x), line_width(text, px));
    draw_cut(img, text, x, baseline, if full > max { px * (max / full).max(0.7) } else { px }, fg);
}

/// One line from `x`, cut with "…" at the right edge.
fn draw_cut(img: &mut RgbImage, text: &str, x: f32, baseline: f32, px: f32, fg: [u8; 3]) {
    let max = line_room(img, x);
    let mut text = text.to_string();
    // The tolerance keeps rounding from cutting a text that was just shrunk to fit.
    while line_width(&text, px) > max * 1.01 && text.chars().count() > 1 {
        let keep = text.trim_end_matches('…').chars().count().saturating_sub(1);
        text = text.chars().take(keep).chain(['…']).collect();
    }
    draw_run(img, fonts(), &text, x, baseline, px, fg);
}



fn luma(c: [u8; 3]) -> f32 {
    0.299 * c[0] as f32 + 0.587 * c[1] as f32 + 0.114 * c[2] as f32
}

/// Render a plain (non-plugin) key face.
pub fn render_key(cfg: Option<&KeyCfg>, size: u32) -> RgbImage {
    let Some(cfg) = cfg else { return RgbImage::from_pixel(size, size, Rgb([0, 0, 0])) };
    let icon = cfg.icon.as_deref().and_then(|p| load_image(std::path::Path::new(p)));
    compose(cfg.color, icon.as_ref(), &cfg.label, None, size)
}

/// What a key shows: background, optional picture, title and an optional OK/alert flash.
pub fn compose(color: [u8; 3], image: Option<&DynamicImage>, title: &str, flash: Option<bool>, size: u32) -> RgbImage {
    compose_over(RgbImage::from_pixel(size, size, Rgb(color)), image, title, flash)
}

/// `compose` on a given background (a flat colour or a piece of the deck wallpaper).
pub fn compose_over(mut img: RgbImage, image: Option<&DynamicImage>, title: &str, flash: Option<bool>) -> RgbImage {
    let size = img.width();
    let flat = img.pixels().all(|p| p == img.get_pixel(0, 0));
    let color = img.get_pixel(0, 0).0;
    if let Some(pic) = image {
        let pic = pic.resize_to_fill(size, size, imageops::FilterType::Triangle).to_rgba8();
        for (dst, src) in img.pixels_mut().zip(pic.pixels()) {
            let a = src.0[3] as u32;
            for c in 0..3 {
                dst.0[c] = ((src.0[c] as u32 * a + dst.0[c] as u32 * (255 - a)) / 255) as u8;
            }
        }
    }
    if let Some(ok) = flash {
        let tint: [u32; 3] = if ok { [40, 170, 80] } else { [210, 50, 40] };
        for p in img.pixels_mut() {
            for (v, t) in p.0.iter_mut().zip(tint) {
                *v = ((*v as u32 + t * 3) / 4) as u8;
            }
        }
        draw_text(&mut img, if ok { "OK" } else { "!" }, [255, 255, 255], false);
        return img;
    }
    if (image.is_some() || !flat) && !title.is_empty() {
        // Title over a picture: white with a dark shadow, at the bottom (Stream Deck default).
        draw_text_at(&mut img, title, [0, 0, 0], true, 1);
        draw_text_at(&mut img, title, [255, 255, 255], true, 0);
    } else {
        let fg = if luma(color) > 140.0 { [0, 0, 0] } else { [255, 255, 255] };
        draw_text(&mut img, title, fg, false);
    }
    img
}

fn draw_text(img: &mut RgbImage, text: &str, fg: [u8; 3], bottom: bool) {
    draw_text_at(img, text, fg, bottom, 0)
}

fn draw_text_at(img: &mut RgbImage, text: &str, fg: [u8; 3], bottom: bool, offset: i32) {
    let fonts = fonts();
    if !fonts.is_empty() {
        return draw_vector_text(img, fonts, text, fg, bottom, offset);
    }
    // Last resort: 8x8 bitmap font (ASCII only; other chars become '?').
    let size = img.width();
    let fg = Rgb(fg);
    let scale = if text.chars().count() <= (size / 16) as usize { 2 } else { 1 };
    let cw = 8 * scale;
    let per_line = (size / cw).max(1) as usize;
    let chars: Vec<char> = text.chars().collect();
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
}

/// Load PNG/JPEG/SVG from disk.
pub fn load_image(path: &std::path::Path) -> Option<DynamicImage> {
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg")) {
        return render_svg(&std::fs::read(path).ok()?);
    }
    image::open(path).ok()
}

/// Rasterize an SVG to 144x144 (the largest key size we drive).
pub fn render_svg(data: &[u8]) -> Option<DynamicImage> {
    let tree = resvg::usvg::Tree::from_data(data, &resvg::usvg::Options::default()).ok()?;
    let edge = 144u32;
    let mut pix = resvg::tiny_skia::Pixmap::new(edge, edge)?;
    let s = tree.size();
    let k = edge as f32 / s.width().max(s.height());
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(k, k), &mut pix.as_mut());
    // tiny-skia stores premultiplied alpha.
    let mut out = image::RgbaImage::new(edge, edge);
    for (dst, p) in out.pixels_mut().zip(pix.pixels()) {
        let c = p.demultiply();
        *dst = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    Some(DynamicImage::ImageRgba8(out))
}

/// Decode a `data:` URL as sent by Stream Deck plugins (`setImage`): base64 PNG/JPEG/SVG or URL-encoded SVG.
pub fn decode_data_url(url: &str) -> Option<DynamicImage> {
    use base64::Engine;
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let bytes = if meta.ends_with(";base64") {
        base64::engine::general_purpose::STANDARD.decode(data.trim()).ok()?
    } else {
        percent_encoding::percent_decode_str(data).collect()
    };
    if meta.starts_with("image/svg") {
        render_svg(&bytes)
    } else {
        image::load_from_memory(&bytes).ok()
    }
}

pub fn encode_png(img: &RgbImage) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    let _ = img.write_to(&mut out, image::ImageFormat::Png);
    out.into_inner()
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
    #[test]
    fn data_urls() {
        use base64::Engine;
        let png = encode_png(&RgbImage::from_pixel(2, 2, Rgb([255, 0, 0])));
        let b64 = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(png));
        assert_eq!(decode_data_url(&b64).unwrap().to_rgb8().get_pixel(0, 0).0, [255, 0, 0]);
        let svg = "data:image/svg+xml;charset=utf8,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 4 4'%3E%3Crect width='4' height='4' fill='%2300ff00'/%3E%3C/svg%3E";
        assert_eq!(decode_data_url(svg).unwrap().to_rgb8().get_pixel(72, 72).0, [0, 255, 0]);
        assert!(decode_data_url("not a data url").is_none());
    }
    #[test]
    fn dial_faces() {
        let face = |title, level| dial_face(&DialFace { color: [0, 0, 0], accent: [255, 0, 0], icon: None, title, value: "50%", level }, 200, 100);
        let img = face("Volume", Some(0.5));
        assert_eq!(img.dimensions(), (200, 100));
        assert_eq!(img.get_pixel(40, 86).0, [255, 0, 0], "filled half");
        assert!(img.get_pixel(160, 86).0[0] < 100 && img.get_pixel(160, 86).0[1] > 0, "empty half");
        assert_eq!(face("Volume", None).get_pixel(40, 86).0, [0, 0, 0], "no bar");
        // Too long: cut before the right edge; tiny pictures don't panic.
        let img = face(&"긴 제목 ".repeat(20), Some(2.0));
        assert!((0..60).all(|y| img.get_pixel(198, y).0 == [0, 0, 0]));
        dial_face(&DialFace { color: [255; 3], accent: [0; 3], icon: None, title: "", value: "x", level: Some(0.0) }, 8, 4);
        for t in ["", " ", "a", "두 줄이 넘는 아주 긴 노래 제목입니다 정말로", "Supercalifragilisticexpialidocious"] {
            let img = media_face([0; 3], None, t, t, false, 200, 100);
            assert!((0..100).all(|y| img.get_pixel(199, y).0 == [0, 0, 0]));
            media_face([0; 3], None, t, t, true, 8, 4);
        }
    }
    #[test]
    fn picture_and_flash() {
        let red = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 8, Rgb([255, 0, 0])));
        let img = compose([0, 0, 0], Some(&red), "", None, 72);
        assert_eq!(img.get_pixel(36, 36).0, [255, 0, 0]);
        let ok = compose([0, 0, 0], None, "", Some(true), 72);
        assert!(ok.get_pixel(2, 2).0[1] > ok.get_pixel(2, 2).0[0], "showOk tints green");
    }
}
