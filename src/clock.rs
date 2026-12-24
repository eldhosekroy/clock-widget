//! Lays out the time and date, and draws them over the glass.

use crate::color::Rgb;
use crate::glass::{Glass, Layout};
use crate::text::{Font, Glyph, Mask};
use crate::wide;
use std::ptr::null;
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::Globalization::{GetDateFormatEx, GetLocaleInfoEx, LOCALE_ITIME};

const TIME_SIZE: f32 = 78.0;
const DATE_SIZE: f32 = 14.5;
const GAP: f32 = 17.0; // between the digits and the date

const TIME_FONTS: [(&str, i32); 3] = [
    ("Segoe UI Variable Display Semil", 350),
    ("Segoe UI Semilight", 350),
    ("Segoe UI", 300),
];
const DATE_FONTS: [(&str, i32); 3] = [
    ("Segoe UI Variable Text Semibold", 600),
    ("Segoe UI Semibold", 600),
    ("Segoe UI", 600),
];

/// The user's Windows setting: 24-hour clock or not.
pub fn system_uses_24h() -> bool {
    let mut buf = [0u16; 4];
    unsafe { GetLocaleInfoEx(null(), LOCALE_ITIME, buf.as_mut_ptr(), 4) > 0 && buf[0] == b'1' as u16 }
}

pub fn time_text(hour: u16, minute: u16, h24: bool) -> String {
    if h24 {
        format!("{hour:02}:{minute:02}")
    } else {
        format!("{}:{minute:02}", (hour + 11) % 12 + 1)
    }
}

/// "Thursday, 24 December" in the given Windows language (`None` = the user's).
fn date_text(t: &SYSTEMTIME, locale: Option<&str>) -> String {
    let locale = locale.map(wide);
    let name = locale.as_ref().map_or(null(), |l| l.as_ptr());
    let mut buf = [0u16; 80];
    let n = unsafe {
        GetDateFormatEx(name, 0, t, wide("dddd, d MMMM").as_ptr(), buf.as_mut_ptr(), 80, null())
    };
    String::from_utf16_lossy(&buf[..(n - 1).max(0) as usize])
}

struct Placed {
    ch: u16,
    glyph: Glyph,
    x: f32,
    y: f32,
}

/// The time and date, measured and placed in the window.
pub struct Face {
    pub time: String,
    pub date: String,
    digits: Vec<Placed>,
    letters: Vec<Placed>,
    time_size: f32,
    date_size: f32,
}

impl Face {
    pub fn new(layout: &Layout, now: &SYSTEMTIME, h24: bool, show_date: bool) -> Face {
        let s = layout.scale;
        let time = time_text(now.wHour, now.wMinute, h24);
        let digit_font = Font::open(&TIME_FONTS);
        let (top, _) = digit_font.glyph(b'0' as u16).extent();
        let digit_height = -top * TIME_SIZE * s;

        let (mut date, mut letters, mut date_size, mut cap) = (String::new(), Vec::new(), 0.0, 0.0);
        if show_date {
            let font = Font::open(&DATE_FONTS);
            date = date_text(now, None);
            if !font.has_all(&date) {
                date = date_text(now, Some("en-GB")); // script the font can't draw
            }
            cap = -font.glyph(b'H' as u16).extent().0;
            letters = line(&font, &date);
            // Long day and month names shrink to fit.
            let room = layout.panel.0 * 0.86 / width(&letters).max(0.1);
            date_size = (DATE_SIZE * s).min(room);
        }
        let gap = if show_date { GAP * s } else { 0.0 };
        let block = digit_height + gap + cap * date_size;
        let base = (layout.h as f32 - block) / 2.0 + digit_height;

        let mut digits = line(&digit_font, &time);
        for p in &mut digits {
            if p.ch == b':' as u16 {
                // The colon sits low by default; centre it on the digits.
                let (a, b) = p.glyph.extent();
                p.y = top / 2.0 - (a + b) / 2.0;
            }
        }
        let mut face = Face { time, date, digits, letters, time_size: TIME_SIZE * s, date_size };
        let middle = layout.w as f32 / 2.0;
        settle(&mut face.digits, face.time_size, middle, base);
        settle(&mut face.letters, date_size, middle, base + gap + cap * date_size);
        face
    }

    /// Draws onto a copy of the glass. `from` is the previous face and how far
    /// the change to this one has come (0..1): old digits drift up and fade
    /// while new ones rise into place.
    pub fn draw(&self, px: &mut [u32], glass: &Glass, from: Option<(&Face, f32)>) {
        px.copy_from_slice(&glass.px);
        let w = glass.layout.w;
        let colors = glass.palette;
        let ink = |p: &Placed| if p.ch == b':' as u16 { colors.colon } else { colors.time };
        let size = self.time_size;
        let (old, t) = from.map_or((None, 1.0), |(f, t)| (Some(f), 1.0 - (1.0 - t).powi(3)));
        let drift = size * 0.16;
        for (i, p) in self.digits.iter().enumerate() {
            let same = old.map_or(true, |o| {
                o.digits.len() == self.digits.len() && o.digits[i].ch == p.ch
            });
            let (dy, a) = if same { (0.0, 1.0) } else { ((1.0 - t) * drift, t) };
            stamp(px, w, p, dy, size, ink(p), a);
        }
        for p in &self.letters {
            stamp(px, w, p, 0.0, self.date_size, colors.date, 1.0);
        }
        if let Some(o) = old {
            for (i, p) in o.digits.iter().enumerate() {
                if o.digits.len() != self.digits.len() || self.digits[i].ch != p.ch {
                    stamp(px, w, p, -t * drift, size, ink(p), 1.0 - t);
                }
            }
        }
    }
}

/// Places characters one after another, in ems.
fn line(font: &Font, text: &str) -> Vec<Placed> {
    let mut x = 0.0;
    text.encode_utf16()
        .map(|ch| {
            let glyph = font.glyph(ch);
            let placed = Placed { ch, x, y: 0.0, glyph };
            x += placed.glyph.advance;
            placed
        })
        .collect()
}

fn width(line: &[Placed]) -> f32 {
    line.last().map_or(0.0, |p| p.x + p.glyph.advance)
}

/// Scales a line from ems to pixels and centres it on `middle`.
fn settle(line: &mut [Placed], size: f32, middle: f32, baseline: f32) {
    let left = middle - width(line) * size / 2.0;
    for p in line {
        p.x = left + p.x * size;
        p.y = baseline + p.y * size;
    }
}

fn stamp(px: &mut [u32], w: usize, p: &Placed, dy: f32, size: f32, color: Rgb, opacity: f32) {
    let (top, bottom) = p.glyph.extent();
    if top > bottom || opacity <= 0.0 {
        return; // a space, or fully faded
    }
    // Only the block around the character is rasterised.
    let pad = 2.0 + size * 0.1;
    let (x0, y0) = ((p.x - pad).floor(), (p.y + dy + top * size - 2.0).floor());
    let mw = (p.glyph.advance * size + 2.0 * pad).ceil() as usize + 1;
    let mut mask = Mask::new(mw, ((bottom - top) * size + 4.0).ceil() as usize + 1);
    mask.add(&p.glyph, p.x - x0, p.y + dy - y0, size);
    let h = px.len() / w;
    let ink = color.map(|c| c * 255.0);
    mask.coverage(|x, y, c| {
        let (x, y) = (x as i32 + x0 as i32, y as i32 + y0 as i32);
        if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
            return;
        }
        let dst = &mut px[y as usize * w + x as usize];
        let a = c * opacity;
        let mix = |shift: u32, v: f32| {
            let d = (*dst >> shift & 255) as f32;
            ((d + (v - d) * a + 0.5) as u32) << shift
        };
        *dst = mix(24, 255.0) | mix(16, ink[0]) | mix(8, ink[1]) | mix(0, ink[2]);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_correctly() {
        let all = [(0, 5, "00:05", "12:05"), (9, 0, "09:00", "9:00"), (12, 30, "12:30", "12:30"), (23, 59, "23:59", "11:59")];
        for (h, m, a, b) in all {
            assert_eq!(time_text(h, m, true), a);
            assert_eq!(time_text(h, m, false), b);
        }
    }

    #[test]
    fn everything_fits_in_the_panel() {
        // Wednesday 30 September 2026: about the longest English date.
        let t = SYSTEMTIME { wYear: 2026, wMonth: 9, wDay: 30, wDayOfWeek: 3, wHour: 20, wMinute: 58, wSecond: 0, wMilliseconds: 0 };
        for scale in [0.8, 1.0, 1.5, 2.6] {
            let layout = Layout::new(scale);
            let face = Face::new(&layout, &t, true, true);
            let (left, right) = (layout.margin as f32, layout.margin as f32 + layout.panel.0);
            for (line, size) in [(&face.digits, face.time_size), (&face.letters, face.date_size)] {
                assert!(line[0].x > left + 8.0 * scale);
                let last = line.last().unwrap();
                assert!(last.x + last.glyph.advance * size < right - 8.0 * scale);
            }
        }
        assert_eq!(date_text(&t, Some("en-GB")), "Wednesday, 30 September");
    }
}
