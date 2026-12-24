//! Text drawn from the font's own curves, so it is smooth at any size.

use crate::wide;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::HANDLE;
use windows_sys::Win32::Graphics::Gdi::*;

/// The clock's own font: Inter, close in style to the one on a Mac. This copy
/// holds only the characters of the time and of dates in Latin script.
const INTER: &[u8] = include_bytes!("../fonts/Inter-SemiBold.ttf");
const INTER_NAME: (&str, i32) = ("Inter SemiBold", 600);

/// Outlines are read at this size, then scaled.
const EM: i32 = 1024;

type Point = (f32, f32);

/// One character: closed outlines made of short straight lines. Units are ems,
/// y grows downwards, and the baseline is at 0.
#[derive(Clone)]
pub struct Glyph {
    pub advance: f32,
    outlines: Vec<Vec<Point>>,
}

impl Glyph {
    /// Top and bottom of the ink.
    pub fn extent(&self) -> (f32, f32) {
        let ys = || self.outlines.iter().flatten().map(|p| p.1);
        (ys().fold(f32::MAX, f32::min), ys().fold(f32::MIN, f32::max))
    }
}

pub struct Font {
    dc: HDC,
    font: HFONT,
    old: HGDIOBJ,
    /// The built-in font, registered for this app only while it is in use.
    private: HANDLE,
}

impl Font {
    /// The built-in font.
    pub fn inter() -> Font {
        unsafe {
            let mut count = 0u32;
            let private = AddFontMemResourceEx(INTER.as_ptr() as _, INTER.len() as u32, null(), &mut count);
            let mut font = Font::open(&[INTER_NAME, ("Segoe UI Semibold", 600)]);
            font.private = private;
            font
        }
    }

    /// Opens the first font in the list that is installed. The last one is
    /// used no matter what (Windows then picks the closest match).
    pub fn open(names: &[(&str, i32)]) -> Font {
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let mut opened = None;
            for (name, weight) in names {
                let face = wide(name);
                let font = CreateFontW(-EM, 0, 0, 0, *weight, 0, 0, 0, 1, 0, 0, 0, 0, face.as_ptr());
                let previous = SelectObject(dc, font as _);
                if let Some((last, old)) = opened.replace((font, previous)) {
                    DeleteObject(last as _);
                    opened = Some((font, old)); // keep the DC's original font
                }
                let mut got = [0u16; 64];
                let len = GetTextFaceW(dc, 64, got.as_mut_ptr()) as usize;
                if got[..len.min(64)] == face[..] {
                    break;
                }
            }
            let (font, old) = opened.expect("at least one font name");
            Font { dc, font, old, private: null_mut() }
        }
    }

    pub fn has_all(&self, text: &str) -> bool {
        let text: Vec<u16> = text.encode_utf16().collect();
        let mut index = vec![0u16; text.len()];
        unsafe {
            GetGlyphIndicesW(self.dc, text.as_ptr(), text.len() as i32, index.as_mut_ptr(), 1);
        }
        !index.contains(&0xffff)
    }

    pub fn glyph(&self, ch: u16) -> Glyph {
        unsafe {
            let one = FIXED { fract: 0, value: 1 };
            let zero = FIXED { fract: 0, value: 0 };
            let identity = MAT2 { eM11: one, eM12: zero, eM21: zero, eM22: one };
            let mut info: GLYPHMETRICS = std::mem::zeroed();
            let format = GGO_NATIVE | GGO_UNHINTED;
            let size = GetGlyphOutlineW(self.dc, ch as u32, format, &mut info, 0, null_mut(), &identity);
            let mut data = Vec::new();
            if size != u32::MAX && size > 0 {
                data.resize(size as usize, 0u8);
                GetGlyphOutlineW(self.dc, ch as u32, format, &mut info, size, data.as_mut_ptr() as _, &identity);
            }
            Glyph { advance: info.gmCellIncX as f32 / EM as f32, outlines: read_outlines(&data) }
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.font as _);
            DeleteDC(self.dc);
            if !self.private.is_null() {
                RemoveFontMemResourceEx(self.private);
            }
        }
    }
}

/// Parses the TTPOLYGONHEADER / TTPOLYCURVE records Windows returns.
fn read_outlines(data: &[u8]) -> Vec<Vec<Point>> {
    let u16_at = |i: usize| u16::from_le_bytes([data[i], data[i + 1]]);
    let fixed = |i: usize| (u16_at(i + 2) as i16) as f32 + u16_at(i) as f32 / 65536.0;
    let point = |i: usize| (fixed(i) / EM as f32, -fixed(i + 4) / EM as f32);
    let mut outlines = Vec::new();
    let mut at = 0;
    while at + 16 <= data.len() {
        let end = at + u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]) as usize;
        let mut line = vec![point(at + 8)];
        at += 16;
        while at + 4 <= end {
            let (kind, count) = (u16_at(at), u16_at(at + 2) as usize);
            let p = |i: usize| point(at + 4 + i * 8);
            if kind == 2 {
                // Quadratic curves; the points between two controls are implied.
                for i in 0..count - 1 {
                    let (from, control) = (*line.last().unwrap(), p(i));
                    let to = if i + 2 < count {
                        ((control.0 + p(i + 1).0) / 2.0, (control.1 + p(i + 1).1) / 2.0)
                    } else {
                        p(count - 1)
                    };
                    const STEPS: i32 = 10;
                    for s in 1..=STEPS {
                        let t = s as f32 / STEPS as f32;
                        let (a, b, c) = ((1.0 - t) * (1.0 - t), 2.0 * t * (1.0 - t), t * t);
                        line.push((
                            a * from.0 + b * control.0 + c * to.0,
                            a * from.1 + b * control.1 + c * to.1,
                        ));
                    }
                }
            } else {
                line.extend((0..count).map(p));
            }
            at += 4 + count * 8;
        }
        line.push(line[0]);
        outlines.push(line);
        at = end;
    }
    outlines
}

/// How much of each pixel is covered by ink, for one block of the window.
pub struct Mask {
    pub w: usize,
    pub h: usize,
    ink: Vec<f32>,
}

impl Mask {
    pub fn new(w: usize, h: usize) -> Mask {
        Mask { w, h, ink: vec![0.0; w * h + 2] }
    }

    /// Adds a character with its origin at `x`, baseline at `y`, `size` pixels per em.
    pub fn add(&mut self, glyph: &Glyph, x: f32, y: f32, size: f32) {
        for outline in &glyph.outlines {
            for pair in outline.windows(2) {
                let [a, b] = [pair[0], pair[1]].map(|p| (x + p.0 * size, y + p.1 * size));
                self.edge(a, b);
            }
        }
    }

    /// Exact-area rasteriser: each edge adds its signed area to the pixels it
    /// crosses, and `coverage` sums along the row to fill the inside.
    fn edge(&mut self, a: Point, b: Point) {
        if a.1 == b.1 {
            return;
        }
        let (dir, a, b) = if a.1 < b.1 { (1.0, a, b) } else { (-1.0, b, a) };
        let slope = (b.0 - a.0) / (b.1 - a.1);
        let limit = (self.w - 1) as f32;
        let mut x = a.0 - a.1.min(0.0) * slope;
        for row in a.1.max(0.0) as usize..self.h.min(b.1.max(0.0).ceil() as usize) {
            let start = row * self.w;
            let dy = ((row + 1) as f32).min(b.1) - (row as f32).max(a.1);
            let next = x + slope * dy;
            let d = dy * dir;
            let (x0, x1) = if x < next { (x, next) } else { (next, x) };
            let (x0, x1) = (x0.clamp(0.0, limit), x1.clamp(0.0, limit));
            let first = x0 as usize;
            let last = x1.ceil() as usize;
            if last <= first + 1 {
                let mid = (x0 + x1) / 2.0 - first as f32;
                self.ink[start + first] += d * (1.0 - mid);
                self.ink[start + first + 1] += d * mid;
            } else {
                let per = 1.0 / (x1 - x0);
                let into = x0 - first as f32;
                let a0 = 0.5 * per * (1.0 - into) * (1.0 - into);
                let left = x1 - last as f32 + 1.0;
                let am = 0.5 * per * left * left;
                self.ink[start + first] += d * a0;
                if last == first + 2 {
                    self.ink[start + first + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = per * (1.5 - into);
                    self.ink[start + first + 1] += d * (a1 - a0);
                    for i in first + 2..last - 1 {
                        self.ink[start + i] += d * per;
                    }
                    let a2 = a1 + (last - first - 3) as f32 * per;
                    self.ink[start + last - 1] += d * (1.0 - a2 - am);
                }
                self.ink[start + last] += d * am;
            }
            x = next;
        }
    }

    /// Calls `f(x, y, coverage)` for every pixel that has ink.
    pub fn coverage(&self, mut f: impl FnMut(usize, usize, f32)) {
        for y in 0..self.h {
            let mut sum = 0.0;
            for x in 0..self.w {
                sum += self.ink[y * self.w + x];
                let c = sum.abs().min(1.0);
                if c > 0.004 {
                    f(x, y, c);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn total(mask: &Mask) -> f32 {
        let mut sum = 0.0;
        mask.coverage(|_, _, c| sum += c);
        sum
    }

    #[test]
    fn square_covers_its_exact_area() {
        let square = Glyph {
            advance: 1.0,
            outlines: vec![vec![(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)]],
        };
        let mut m = Mask::new(20, 20);
        m.add(&square, 3.25, 4.5, 10.0);
        assert!((total(&m) - 100.0).abs() < 0.01, "{}", total(&m));
    }

    #[test]
    fn built_in_font_is_really_used() {
        let inter = Font::inter();
        let mut name = [0u16; 64];
        let len = unsafe { GetTextFaceW(inter.dc, 64, name.as_mut_ptr()) } as usize;
        assert_eq!(name[..len], wide(INTER_NAME.0)[..]);
        let zero = inter.glyph('0' as u16);
        assert!(zero.advance > 0.5 && zero.extent().0 < -0.7, "{}", zero.advance);
        assert!(inter.has_all("Thursday, 24 December 0123456789:"));
        assert!(inter.has_all("Mittwoch, 3. März samedi août sábado año środa"));
        assert!(!inter.has_all("Четверг"));
    }

    #[test]
    fn real_glyphs_have_sane_ink() {
        let font = Font::open(&[("Segoe UI", 400)]);
        assert!(font.has_all("0123456789:"));
        let (top, bottom) = font.glyph('0' as u16).extent();
        assert!(top < -0.6 && top > -0.8 && bottom.abs() < 0.05, "{top} {bottom}");
        let mut m = Mask::new(100, 100);
        m.add(&font.glyph('8' as u16), 10.0, 90.0, 100.0);
        let ink = total(&m);
        assert!(ink > 500.0 && ink < 2500.0, "{ink}");
        assert_eq!(font.glyph(' ' as u16).outlines.len(), 0);
    }
}
