//! Window tint from a cover, per `tokens.md` "Window background: the cover tint":
//! sample 16 x 16, drop near-black and near-white pixels, bin by hue weighted by
//! saturation, clamp, then darken `tint-a` until secondary text keeps 4.5:1.
//! Pure and allocation-light; it runs on the cover fetch task, never the UI thread.

use iced::Color;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Hsl {
    h: f32, // degrees 0..360
    s: f32, // 0..1
    l: f32, // 0..1
}

fn to_hsl([r, g, b]: [u8; 3]) -> Hsl {
    let (r, g, b) = (r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d == 0.0 {
        return Hsl { h: 0.0, s: 0.0, l };
    }
    let s = d / (1.0 - (2.0 * l - 1.0).abs());
    let h = if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    Hsl { h, s, l }
}

fn to_rgb(c: Hsl) -> Color {
    let a = c.s * c.l.min(1.0 - c.l);
    let f = |n: f32| {
        let k = (n + c.h / 30.0).rem_euclid(12.0);
        c.l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    Color::from_rgb(f(0.0), f(8.0), f(4.0))
}

/// WCAG relative luminance.
pub fn luminance(c: Color) -> f32 {
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

const BINS: usize = 12;
const MAX_LUMINANCE_A: f32 = 0.050;

/// `(tint-a, tint-b)` for the cover's pixels (RGB, any count; callers pass 16 x 16),
/// or `None` when the cover is greyscale and the fallback tint applies.
pub fn extract(pixels: &[[u8; 3]]) -> Option<(Color, Color)> {
    if pixels.is_empty() {
        return None;
    }
    let all: Vec<Hsl> = pixels.iter().map(|&p| to_hsl(p)).collect();
    let mid = all.iter().filter(|c| (0.08..=0.92).contains(&c.l)).count();
    // Keep all pixels when more than 80 % are near-black or near-white.
    let keep_all = (all.len() - mid) as f32 > 0.8 * all.len() as f32;
    let kept: Vec<Hsl> = all.into_iter().filter(|c| keep_all || (0.08..=0.92).contains(&c.l)).collect();
    let mean_s = kept.iter().map(|c| c.s).sum::<f32>() / kept.len() as f32;
    if mean_s < 0.06 {
        return None;
    }
    // Per bin: weight (sum of saturation), and sums for a circular mean hue and mean saturation.
    let mut weight = [0f32; BINS];
    let mut sx = [0f32; BINS];
    let mut sy = [0f32; BINS];
    let mut ss = [0f32; BINS];
    let mut n = [0u32; BINS];
    for c in &kept {
        let b = ((c.h / 30.0) as usize).min(BINS - 1);
        weight[b] += c.s;
        let rad = c.h.to_radians();
        sx[b] += rad.cos() * c.s;
        sy[b] += rad.sin() * c.s;
        ss[b] += c.s;
        n[b] += 1;
    }
    let mean = |b: usize| -> (f32, f32) {
        let h = sy[b].atan2(sx[b]).to_degrees().rem_euclid(360.0);
        (h, ss[b] / n[b].max(1) as f32)
    };
    let heaviest = (0..BINS).max_by(|&x, &y| weight[x].total_cmp(&weight[y]))?;
    let (ah, as_) = mean(heaviest);
    let hue_gap = |h: f32| {
        let d = (h - ah).abs() % 360.0;
        d.min(360.0 - d)
    };
    let second = (0..BINS)
        .filter(|&b| b != heaviest && n[b] > 0 && hue_gap(mean(b).0) >= 60.0)
        .max_by(|&x, &y| weight[x].total_cmp(&weight[y]));
    let (bh, bs) = second.map_or((ah, as_), mean);

    let mut a = Hsl { h: ah, s: as_.min(0.45), l: 0.20 };
    let b = Hsl { h: bh, s: bs.min(0.35), l: 0.08 };
    // Contrast guard: secondary text (#F5F6F6 at 66 %) stays at 4.5:1 or better on tint-a.
    while luminance(to_rgb(a)) > MAX_LUMINANCE_A && a.l > 0.0 {
        a.l = (a.l - 0.01).max(0.0);
    }
    Some((to_rgb(a), to_rgb(b)))
}

/// Downscale decoded RGBA to 16 x 16 and extract. Called on the fetch task.
pub fn from_rgba(img: &image::RgbaImage) -> Option<(Color, Color)> {
    let small = image::imageops::resize(img, 16, 16, image::imageops::FilterType::Triangle);
    let px: Vec<[u8; 3]> = small.pixels().map(|p| [p[0], p[1], p[2]]).collect();
    extract(&px)
}

/// The cover blurred into soft colour for the full-screen player: `(side, RGBA)`, made once per song from a 20 x 20
/// copy of the cover so it costs about a millisecond.
pub fn backdrop(rgba: &[u8], w: u32, h: u32) -> Option<(u32, Vec<u8>)> {
    use image::imageops::{FilterType, resize};
    let img = image::RgbaImage::from_raw(w, h, rgba.to_vec())?;
    let small = resize(&img, 20, 20, FilterType::Triangle);
    let soft = image::imageops::blur(&small, 1.6);
    let mut big = resize(&soft, 160, 160, FilterType::CatmullRom);
    for p in big.pixels_mut() {
        // A little richer than the average: blurring greys colours out.
        let mean = (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 3.0;
        for c in 0..3 {
            p[c] = ((f32::from(p[c]) - mean) * 1.45 + mean).clamp(0.0, 255.0) as u8;
        }
        p[3] = 255;
    }
    Some((160, big.into_raw()))
}

/// One lively colour for a page header, from RGBA pixels: the cover's main hue, kept bright enough to read as that
/// colour and dark enough for white text on it. `None` for a grey cover.
pub fn hue(rgba: &[u8], w: u32, h: u32) -> Option<Color> {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return None;
    }
    let px: Vec<[u8; 3]> = (0..256)
        .map(|i| {
            let (x, y) = ((i % 16) * w / 16 + w / 32, (i / 16) * h / 16 + h / 32);
            let at = (y.min(h - 1) * w + x.min(w - 1)) * 4;
            [rgba[at], rgba[at + 1], rgba[at + 2]]
        })
        .collect();
    let (a, _) = extract(&px)?;
    let c = to_hsl([(a.r * 255.0) as u8, (a.g * 255.0) as u8, (a.b * 255.0) as u8]);
    let mut out = Hsl { h: c.h, s: (c.s * 1.25).min(0.62), l: 0.36 };
    // Greens and yellows look brighter at the same lightness: hold them all to one luminance.
    while luminance(to_rgb(out)) > 0.13 && out.l > 0.1 {
        out.l -= 0.01;
    }
    Some(to_rgb(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hue_of(c: Color) -> f32 {
        to_hsl([(c.r * 255.0).round() as u8, (c.g * 255.0).round() as u8, (c.b * 255.0).round() as u8]).h
    }

    #[test]
    fn greyscale_cover_uses_the_fallback() {
        let px = vec![[128u8, 128, 128]; 200];
        assert_eq!(extract(&px), None);
        assert_eq!(extract(&[]), None);
    }

    #[test]
    fn teal_cover_gives_a_dark_teal_within_the_contrast_guard() {
        // Mostly teal (like the HARDSTONE PSYCHO sky) with a little orange sunset.
        let mut px = vec![[40u8, 110, 125]; 220];
        px.extend(vec![[220u8, 130, 40]; 36]);
        let (a, b) = extract(&px).expect("colourful cover");
        assert!((hue_of(a) - 190.0).abs() < 8.0, "tint-a hue {}", hue_of(a));
        assert!(luminance(a) <= MAX_LUMINANCE_A + 1e-4);
        // B is the orange bin: at least 60 degrees from A.
        assert!((hue_of(b) - 30.0).abs() < 10.0, "tint-b hue {}", hue_of(b));
        assert!(luminance(b) < luminance(a));
    }

    #[test]
    fn bright_yellow_is_darkened_until_the_guard_holds() {
        let px = vec![[230u8, 220, 30]; 256];
        let (a, b) = extract(&px).unwrap();
        // hsl(57, 45 %, 20 %) is ~0.06 luminance before the guard.
        assert!(luminance(a) <= MAX_LUMINANCE_A + 1e-4);
        assert!(luminance(a) > 0.03, "guard lowers L one step at a time, not to black");
        assert_eq!(hue_of(a).round(), hue_of(b).round()); // no bin 60 degrees away: B = A
    }

    #[test]
    fn near_black_pixels_are_ignored_unless_they_dominate() {
        let mut px = vec![[2u8, 2, 2]; 100];
        px.extend(vec![[200u8, 40, 40]; 156]);
        let (a, _) = extract(&px).unwrap();
        let h = hue_of(a);
        assert!(!(15.0..=345.0).contains(&h), "red, got {h}");
        // 86 % black: everything is kept; 36 red pixels lift mean saturation to ~9 %, so red wins.
        let mut dark = vec![[3u8, 3, 3]; 220];
        dark.extend(vec![[200u8, 40, 40]; 36]);
        let (a, _) = extract(&dark).expect("mean saturation above 6 %");
        assert!(!(15.0..=345.0).contains(&hue_of(a)));
        // 94 % black: mean saturation ~4 %, which counts as greyscale (fallback).
        let mut darker = vec![[3u8, 3, 3]; 240];
        darker.extend(vec![[200u8, 40, 40]; 16]);
        assert_eq!(extract(&darker), None);
    }

    #[test]
    fn hsl_round_trip() {
        for p in [[34u8, 66, 74], [200, 40, 40], [10, 200, 90]] {
            let c = to_rgb(to_hsl(p));
            let back = [(c.r * 255.0).round() as u8, (c.g * 255.0).round() as u8, (c.b * 255.0).round() as u8];
            assert_eq!(back, p);
        }
    }

    #[test]
    fn a_header_colour_keeps_white_text_readable() {
        for rgb in [[250u8, 220, 40], [40, 200, 90], [200, 30, 40], [30, 60, 200], [240, 120, 200]] {
            let img: Vec<u8> = (0..64 * 64).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
            let c = hue(&img, 64, 64).expect("a colour");
            assert!(1.05 / (luminance(c) + 0.05) >= 4.5, "{rgb:?}: {c:?}");
            let d = (hue_of(c) - to_hsl(rgb).h).abs() % 360.0;
            assert!(d.min(360.0 - d) < 12.0, "same hue as the cover");
        }
        let grey: Vec<u8> = (0..64 * 64).flat_map(|_| [120u8, 120, 120, 255]).collect();
        assert_eq!(hue(&grey, 64, 64), None);
        assert_eq!(hue(&[1, 2, 3], 64, 64), None, "too few pixels");
    }
}
