//! Colour maths: finds the wallpaper's main hue and builds a readable palette.

/// sRGB, each channel 0.0..=1.0.
pub type Rgb = [f32; 3];

/// Smallest contrast allowed between the text and the glass behind it
/// (WCAG AA for normal text).
pub const MIN_CONTRAST: f32 = 4.5;

fn to_linear(c: f32) -> f32 {
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }
}

pub fn luminance(c: Rgb) -> f32 {
    0.2126 * to_linear(c[0]) + 0.7152 * to_linear(c[1]) + 0.0722 * to_linear(c[2])
}

pub fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}

/// OKLab lightness, a, b. Used because equal steps look equal to the eye.
fn oklab(c: Rgb) -> [f32; 3] {
    let [r, g, b] = c.map(to_linear);
    let l = (0.412_221_47 * r + 0.536_332_54 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn oklch(l: f32, chroma: f32, hue: f32) -> Rgb {
    let (a, b) = (chroma * hue.cos(), chroma * hue.sin());
    let x = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let y = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let z = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    [
        to_srgb(4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z),
        to_srgb(-1.268_438 * x + 2.609_757_4 * y - 0.341_319_38 * z),
        to_srgb(-0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z),
    ]
}

/// The wallpaper's main hue (radians) and how colourful it is (0 = grey, 1 = vivid).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Accent {
    pub hue: f32,
    pub strength: f32,
}

impl Accent {
    /// Votes for a hue. Vivid mid-tones count most; greys and near-black or
    /// near-white pixels barely count.
    pub fn from_pixels(pixels: impl Iterator<Item = Rgb>) -> Accent {
        const BINS: usize = 24;
        let mut votes = [[0f32; 3]; BINS]; // weight, sum a, sum b
        let (mut chroma_sum, mut count) = (0f32, 0f32);
        for p in pixels {
            let [l, a, b] = oklab(p);
            let chroma = (a * a + b * b).sqrt();
            chroma_sum += chroma;
            count += 1.0;
            if chroma < 0.015 {
                continue;
            }
            let weight = chroma * (1.0 - ((l - 0.62) / 0.55).powi(2)).max(0.05);
            let turn = b.atan2(a) / std::f32::consts::TAU + 0.5;
            let bin = &mut votes[((turn * BINS as f32) as usize).min(BINS - 1)];
            bin[0] += weight;
            bin[1] += a * weight;
            bin[2] += b * weight;
        }
        // Adding both neighbours stops a hue on a bin border from losing.
        let around = |i: usize, k: usize| {
            votes[(i + BINS - 1) % BINS][k] + votes[i][k] + votes[(i + 1) % BINS][k]
        };
        let best = (0..BINS)
            .max_by(|&i, &j| around(i, 0).total_cmp(&around(j, 0)))
            .unwrap_or(0);
        Accent {
            hue: around(best, 2).atan2(around(best, 1)),
            strength: (chroma_sum / count.max(1.0) / 0.06).clamp(0.0, 1.0),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub time: Rgb,
    pub colon: Rgb,
    pub date: Rgb,
    /// Colour laid over the glass, and how much of it.
    pub tint: Rgb,
    pub tint_amount: f32,
    pub light_text: bool,
}

impl Palette {
    /// `darkest` and `brightest` are the extremes of the glass behind the text.
    /// Tries light text on dark glass and dark text on light glass, and keeps
    /// whichever needs less tint, so the wallpaper shows through the most.
    pub fn new(accent: Accent, darkest: Rgb, brightest: Rgb) -> Palette {
        let (h, s) = (accent.hue, accent.strength);
        let mut light = Palette {
            time: oklch(0.985, 0.012 * s, h),
            colon: oklch(0.90, 0.085 * s, h),
            date: oklch(0.95, 0.035 * s, h),
            tint: oklch(0.24, 0.045 * s, h),
            tint_amount: 0.0,
            light_text: true,
        };
        let mut dark = Palette {
            time: oklch(0.20, 0.035 * s, h),
            colon: oklch(0.38, 0.11 * s, h),
            date: oklch(0.29, 0.05 * s, h),
            tint: oklch(0.985, 0.012 * s, h),
            tint_amount: 0.0,
            light_text: false,
        };
        light.tint_amount = light.needed_tint(brightest, 0.10);
        dark.tint_amount = dark.needed_tint(darkest, 0.16);
        // Light text looks calmer on most photos, so it wins near-ties.
        if light.tint_amount <= dark.tint_amount + 0.12 { light } else { dark }
    }

    fn needed_tint(&self, worst: Rgb, start: f32) -> f32 {
        let mut amount = start;
        while amount < 0.9 {
            let glass = mix(worst, self.tint, amount);
            if contrast(self.date, glass).min(contrast(self.time, glass)) >= MIN_CONTRAST {
                break;
            }
            amount += 0.01;
        }
        amount
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_round_trip() {
        for c in [[0.2, 0.5, 0.9], [0.9, 0.1, 0.3], [0.5, 0.5, 0.5]] {
            let [l, a, b] = oklab(c);
            let back = oklch(l, (a * a + b * b).sqrt(), b.atan2(a));
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 0.005, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn text_is_readable_on_any_backdrop() {
        let steps = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];
        for hue in 0..12 {
            let accent = Accent { hue: hue as f32 * 0.5236 - 3.1, strength: 1.0 };
            for r in steps {
                for g in steps {
                    for b in steps {
                        for spread in [0.0, 0.3, 1.0] {
                            let dim = mix([r, g, b], [0.0; 3], spread);
                            let lit = mix([r, g, b], [1.0; 3], spread);
                            let p = Palette::new(accent, dim, lit);
                            for bg in [dim, lit] {
                                let glass = mix(bg, p.tint, p.tint_amount);
                                assert!(contrast(p.time, glass) >= MIN_CONTRAST, "{p:?} {glass:?}");
                                assert!(contrast(p.date, glass) >= MIN_CONTRAST, "{p:?} {glass:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn accent_follows_the_dominant_colour() {
        let blue = [0.1, 0.3, 0.9];
        let grey = [0.5, 0.5, 0.5];
        let a = Accent::from_pixels([blue, blue, grey, blue].into_iter());
        let [_, x, y] = oklab(blue);
        assert!((a.hue - y.atan2(x)).abs() < 0.05);
        assert!(Accent::from_pixels([grey; 9].into_iter()).strength < 0.001);
    }
}
