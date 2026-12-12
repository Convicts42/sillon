//! Décodage des pochettes et couleur d'accent (teinte dominante, éclaircie pour un fond sombre).

use image::{imageops::FilterType, RgbaImage};
use slint::{Rgba8Pixel, SharedPixelBuffer};

pub const NEUTRAL: [u8; 3] = [0xE4, 0xE5, 0xEA];

pub fn decode_cover(bytes: &[u8], max: u32) -> Option<(SharedPixelBuffer<Rgba8Pixel>, [u8; 3])> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let scale = (max as f32 / w.max(h) as f32).min(1.0);
    let sized = if scale < 1.0 {
        let nw = ((w as f32 * scale).round() as u32).max(1);
        let nh = ((h as f32 * scale).round() as u32).max(1);
        image::imageops::resize(&img, nw, nh, FilterType::Triangle)
    } else {
        img.clone()
    };
    let small = image::imageops::resize(&img, 24, 24, FilterType::Triangle);
    let accent = dominant(&small);
    let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(sized.as_raw(), sized.width(), sized.height());
    Some((buf, accent))
}

fn dominant(img: &RgbaImage) -> [u8; 3] {
    // 12 secteurs de teinte ; chaque pixel pèse saturation × luminosité.
    let mut buckets = [[0f32; 4]; 12];
    for p in img.pixels() {
        let [r, g, b, a] = p.0;
        if a < 128 {
            continue;
        }
        let (h, s, v) = rgb_to_hsv(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
        if s < 0.2 || v < 0.2 {
            continue;
        }
        let w = s * v;
        let i = ((h / 30.0) as usize).min(11);
        buckets[i][0] += w;
        buckets[i][1] += r as f32 * w;
        buckets[i][2] += g as f32 * w;
        buckets[i][3] += b as f32 * w;
    }
    let best = buckets.iter().max_by(|a, b| a[0].total_cmp(&b[0])).copied().unwrap_or([0.0; 4]);
    if best[0] < 6.0 {
        return NEUTRAL;
    }
    let (r, g, b) = (best[1] / best[0] / 255.0, best[2] / best[0] / 255.0, best[3] / best[0] / 255.0);
    let (h, s, l) = rgb_to_hsl(r, g, b);
    let (r, g, b) = hsl_to_rgb(h, s.clamp(0.45, 0.85), l.clamp(0.62, 0.72));
    [(r * 255.0).round() as u8, (g * 255.0).round() as u8, (b * 255.0).round() as u8]
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = hue(r, g, b, max, d);
    let s = if max <= 0.0 { 0.0 } else { d / max };
    (h, s, max)
}

fn rgb_to_hsl(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let l = (max + min) / 2.0;
    let s = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    (hue(r, g, b, max, d), s, l)
}

fn hue(r: f32, g: f32, b: f32, max: f32, d: f32) -> f32 {
    if d == 0.0 {
        return 0.0;
    }
    let h = if max == r {
        60.0 * (((g - b) / d) % 6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    if h < 0.0 { h + 360.0 } else { h }
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> (f32, f32, f32) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}
