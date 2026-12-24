//! The look of the widget. To give the clock a different theme, change this
//! file: it only has to turn a `Scene` into the background pixels and a palette.
//!
//! The glass is a rounded slab with a curved rim. Light bends at the rim the
//! way it does in real glass (Snell's law), so the wallpaper is pulled inwards
//! there, with a faint colour fringe, a lit edge and a soft shadow.

use crate::color::{luminance, mix, Palette, Rgb};
use crate::wallpaper::Scene;

/// Blur of the wallpaper behind the glass, at 100% scaling.
pub const BLUR: f32 = 4.0;

const PANEL: (f32, f32) = (286.0, 134.0);
const MARGIN: f32 = 30.0; // room for the shadow
const RADIUS: f32 = 42.0;
const RIM: f32 = 24.0; // width of the curved edge
const THICKNESS: f32 = 24.0;
const DEPTH: f32 = 40.0; // gap between glass and wallpaper
const REFRACTION: f32 = 1.5; // window glass
const FRINGE: f32 = 0.10; // how far red and blue separate
const VIVID: f32 = 1.28; // colour boost inside the glass

/// Sizes in real pixels for a given scale (1.0 = 100% scaling, medium size).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub scale: f32,
    pub w: usize,
    pub h: usize,
    pub margin: i32,
    pub panel: (f32, f32),
}

impl Layout {
    pub fn new(scale: f32) -> Layout {
        let margin = (MARGIN * scale).ceil() as i32;
        let panel = ((PANEL.0 * scale).round(), (PANEL.1 * scale).round());
        Layout {
            scale,
            w: panel.0 as usize + 2 * margin as usize,
            h: panel.1 as usize + 2 * margin as usize,
            margin,
            panel,
        }
    }

    /// Distance inside the edge (negative outside) and the outward direction.
    fn edge(&self, x: f32, y: f32) -> (f32, (f32, f32)) {
        // Slightly squarer than a circle, so the corners flow into the sides.
        const N: f32 = 2.4;
        let r = RADIUS * self.scale;
        let ax = x.abs() - self.panel.0 / 2.0 + r;
        let ay = y.abs() - self.panel.1 / 2.0 + r;
        let (sx, sy) = (x.signum(), y.signum());
        if ax <= 0.0 || ay <= 0.0 {
            return if ax > ay { (r - ax, (sx, 0.0)) } else { (r - ay, (0.0, sy)) };
        }
        let len = (ax.powf(N) + ay.powf(N)).powf(1.0 / N);
        let (gx, gy) = ((ax / len).powf(N - 1.0), (ay / len).powf(N - 1.0));
        let g = (gx * gx + gy * gy).sqrt();
        ((r - len) / g, (sx * gx / g, sy * gy / g))
    }
}

/// What the glass does at each pixel. Depends only on the size, so it is
/// reused while the widget is dragged.
pub struct Lens {
    layout: Layout,
    px: Vec<LensPixel>,
}

#[derive(Clone, Copy, Default)]
struct LensPixel {
    cover: f32,
    shadow: f32,
    light: f32,
    /// How much of the tint applies: less at the rim, so it stays clear.
    body: f32,
    bend: (f32, f32),
}

impl Lens {
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn new(layout: Layout) -> Lens {
        let s = layout.scale;
        let mut px = Vec::with_capacity(layout.w * layout.h);
        for y in 0..layout.h {
            for x in 0..layout.w {
                let cx = x as f32 + 0.5 - layout.w as f32 / 2.0;
                let cy = y as f32 + 0.5 - layout.h as f32 / 2.0;
                let (d, n) = layout.edge(cx, cy);
                let mut p = LensPixel { cover: (d + 0.5).clamp(0.0, 1.0), ..Default::default() };
                if p.cover < 1.0 {
                    let (drop, _) = layout.edge(cx, cy - 5.0 * s);
                    let fade = (1.0 + drop.min(0.0) / (24.0 * s)).max(0.0);
                    p.shadow = 0.20 * fade * fade * fade;
                }
                let sheen = 0.055 * (0.5 - cy / layout.panel.1).clamp(0.0, 1.0);
                if d >= RIM * s {
                    // The flat middle: nothing bends and the edge light is gone.
                    (p.body, p.light) = (1.0, sheen);
                } else if p.cover > 0.0 {
                    let t = (d / (RIM * s)).max(0.03);
                    let height = (1.0 - (1.0 - t).powi(4)).sqrt().sqrt();
                    let slope = ((1.0 - t) / height).powi(3) * THICKNESS / RIM;
                    let angle = slope.atan();
                    let bent = angle - (angle.sin() / REFRACTION).asin();
                    let shift = bent.tan() * (height * THICKNESS + DEPTH) * s;
                    p.bend = (-n.0 * shift, -n.1 * shift);
                    p.body = 0.4 + 0.6 * t;

                    // Lit from the top left; some light leaves at the bottom right.
                    let facing = n.0 * -0.55 + n.1 * -0.835;
                    let lit = facing.max(0.0).powi(2) * 0.85 + (-facing).max(0.0).powi(3) * 0.55 + 0.10;
                    let line = (-(d - 0.6 * s).max(0.0) / (0.75 * s)).exp();
                    // Reaches exactly zero where the rim ends.
                    let glow = (1.0 - d.max(0.0) / (RIM * s)).powi(4) * 0.16;
                    p.light = (lit * (line * 0.85 + glow) + sheen).min(1.0);
                }
                px.push(p);
            }
        }
        Lens { layout, px }
    }
}

/// The finished background: premultiplied BGRA pixels, ready for text on top.
pub struct Glass {
    pub layout: Layout,
    pub px: Vec<u32>,
    pub palette: Palette,
}

impl Glass {
    /// Draws the glass with the window's top-left corner at `at` on the screen.
    pub fn new(lens: &Lens, scene: &Scene, at: (i32, i32)) -> Glass {
        let layout = lens.layout;
        let look = |x: f32, y: f32, bend: (f32, f32)| -> Rgb {
            let c = [1.0 - FRINGE, 1.0, 1.0 + FRINGE];
            let c = [0, 1, 2].map(|i| {
                scene.sample(at.0 as f32 + x + bend.0 * c[i], at.1 as f32 + y + bend.1 * c[i], i)
            });
            let grey = 0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2];
            c.map(|v| (grey + (v - grey) * VIVID).clamp(0.0, 1.0))
        };

        // The darkest and brightest spots behind the text decide the palette.
        let mut spots = Vec::with_capacity(33 * 13);
        for j in 0..13 {
            for i in 0..33 {
                let x = layout.margin as f32 + layout.panel.0 * (0.08 + 0.84 * i as f32 / 32.0);
                let y = layout.margin as f32 + layout.panel.1 * (0.15 + 0.70 * j as f32 / 12.0);
                let c = look(x, y, (0.0, 0.0));
                spots.push((luminance(c), c));
            }
        }
        spots.sort_by(|a, b| a.0.total_cmp(&b.0));
        let edge = spots.len() / 50;
        let brightest = mix(spots[spots.len() - 1 - edge].1, [1.0; 3], 0.045);
        let palette = Palette::new(scene.accent, spots[edge].1, brightest);

        let mut px = Vec::with_capacity(lens.px.len());
        for (i, p) in lens.px.iter().enumerate() {
            if p.cover == 0.0 {
                px.push(((p.shadow * 255.0 + 0.5) as u32) << 24);
                continue;
            }
            let (x, y) = ((i % layout.w) as f32 + 0.5, (i / layout.w) as f32 + 0.5);
            let c = look(x, y, p.bend);
            let c = mix(c, palette.tint, palette.tint_amount * p.body);
            let c = mix(c, [1.0; 3], p.light);
            let alpha = p.cover + p.shadow * (1.0 - p.cover);
            // A trace of noise hides the bands smooth gradients would show.
            let noise = (i as u32).wrapping_mul(0x9E37_79B1);
            let noise = ((noise ^ (noise >> 15)).wrapping_mul(0x85EB_CA77) >> 24) as f32 / 255.0;
            let [r, g, b] = c.map(|v| (v * p.cover * 255.0 + noise).min(alpha * 255.0) as u32);
            px.push(((alpha * 255.0 + 0.5) as u32) << 24 | r << 16 | g << 8 | b);
        }
        Glass { layout, px, palette }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{contrast, MIN_CONTRAST};
    use crate::wallpaper::Area;

    const MON: Area = Area { x: 0, y: 0, w: 1200, h: 800 };

    #[test]
    fn text_area_stays_readable_on_hard_wallpapers() {
        let lens = Lens::new(Layout::new(1.0));
        let scenes: [fn(f32, f32) -> Rgb; 5] = [
            |_, _| [0.0; 3],
            |_, _| [1.0; 3],
            |x, _| [if x < 0.5 { 0.0 } else { 1.0 }; 3],
            |x, y| [x, 0.5, y],
            |x, y| [((x * 90.0) as i32 + (y * 60.0) as i32 & 1) as f32; 3],
        ];
        for (n, f) in scenes.into_iter().enumerate() {
            let scene = Scene::from_fn(MON, BLUR, f);
            for at in [(0, 0), (430, 300), (840, 600)] {
                let glass = Glass::new(&lens, &scene, at);
                let l = glass.layout;
                let (mut bad, mut all) = (0, 0);
                for y in l.h / 3..l.h * 2 / 3 {
                    for x in l.w / 4..l.w * 3 / 4 {
                        let p = glass.px[y * l.w + x];
                        let c = [p >> 16, p >> 8, p].map(|v| (v & 255) as f32 / 255.0);
                        all += 1;
                        bad += (contrast(c, glass.palette.time) < MIN_CONTRAST * 0.93) as i32;
                    }
                }
                assert!(bad * 25 < all, "scene {n} at {at:?}: {bad} of {all} pixels too close");
            }
        }
    }

    #[test]
    fn pixels_are_valid_premultiplied() {
        let lens = Lens::new(Layout::new(1.5));
        let scene = Scene::from_fn(MON, BLUR, |x, y| [x, y, 1.0]);
        let glass = Glass::new(&lens, &scene, (-200, 700)); // hanging off the screen
        assert_eq!(glass.px.len(), glass.layout.w * glass.layout.h);
        for p in &glass.px {
            let a = p >> 24;
            assert!([p >> 16, p >> 8, *p].iter().all(|v| v & 255 <= a), "{p:08x}");
        }
        assert!(glass.px[0] >> 24 <= 1, "the shadow must fade out before the window ends");
    }
}
