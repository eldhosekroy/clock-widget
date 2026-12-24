//! Lays out the time and date, and draws them over the glass.

use crate::color::Rgb;
use crate::glass::{Glass, Layout};
use crate::text::{Font, Glyph, Mask};
use crate::wide;
use std::ptr::null;
use windows_sys::Win32::Foundation::SYSTEMTIME;
use windows_sys::Win32::Globalization::{GetDateFormatEx, GetLocaleInfoEx, LOCALE_ITIME};

// Like a Mac's lock screen: the date on top, large tight digits below.
const TIME_SIZE: f32 = 75.0;
const TIME_SPACING: f32 = -0.02; // extra space between characters, in ems
const DATE_SIZE: f32 = 15.0;
const DATE_SPACING: f32 = -0.005;
const GAP: f32 = 15.5; // between the date and the digits

/// For dates in scripts the built-in font doesn't have, such as Cyrillic.
const OTHER_SCRIPTS: [(&str, i32); 2] = [("Segoe UI Variable Text Semibold", 600), ("Segoe UI Semibold", 600)];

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
        let inter = Font::inter();
        // Flat-topped "1" rather than "0", whose curve reaches a little higher.
        let (top, _) = inter.glyph(b'1' as u16).extent();
        let digit_height = -top * TIME_SIZE * s;

        let (mut date, mut letters, mut date_size, mut cap) = (String::new(), Vec::new(), 0.0, 0.0);
        if show_date {
            date = date_text(now, None);
            let other = (!inter.has_all(&date)).then(|| Font::open(&OTHER_SCRIPTS));
            if other.as_ref().is_some_and(|font| !font.has_all(&date)) {
                date = date_text(now, Some("en-GB")); // a script neither can draw
            }
            let font = other.as_ref().unwrap_or(&inter);
            cap = -font.glyph(b'H' as u16).extent().0;
            letters = line(font, &date, DATE_SPACING);
            // Long day and month names shrink to fit.
            let room = layout.panel.0 * 0.86 / width(&letters).max(0.1);
            date_size = (DATE_SIZE * s).min(room);
        }
        let gap = if show_date { GAP * s } else { 0.0 };
        let block = digit_height + gap + cap * date_size;
        let date_base = (layout.h as f32 - block) / 2.0 + cap * date_size;
        let base = date_base + gap + digit_height;

        let mut digits = line(&inter, &time, TIME_SPACING);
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
        settle(&mut face.letters, date_size, middle, date_base);
        face
    }

    /// Draws onto a copy of the glass. `from` is the previous face and how far
    /// the change to this one has come (0..1): old digits drift up and fade
    /// while new ones rise into place, and the rest slide over to make room.
    pub fn draw(&self, px: &mut [u32], glass: &Glass, from: Option<(&Face, f32)>) {
        px.copy_from_slice(&glass.px);
        let w = glass.layout.w;
        let colors = glass.palette;
        let size = self.time_size;
        let (old, t) = from.map_or((None, 1.0), |(f, t)| (Some(f), 1.0 - (1.0 - t).powi(3)));
        let drift = size * 0.16;
        for (i, p) in self.digits.iter().enumerate() {
            let stays = |o: &&Face| o.digits.len() == self.digits.len() && o.digits[i].ch == p.ch;
            let (dx, dy, a) = match (old, old.filter(stays)) {
                (None, _) => (0.0, 0.0, 1.0),
                (_, Some(o)) => ((1.0 - t) * (o.digits[i].x - p.x), 0.0, 1.0),
                _ => (0.0, (1.0 - t) * drift, t),
            };
            stamp(px, w, p, (dx, dy), size, colors.time, a);
        }
        for p in &self.letters {
            stamp(px, w, p, (0.0, 0.0), self.date_size, colors.date, 1.0);
        }
        if let Some(o) = old {
            for (i, p) in o.digits.iter().enumerate() {
                if o.digits.len() != self.digits.len() || self.digits[i].ch != p.ch {
                    stamp(px, w, p, (0.0, -t * drift), size, colors.time, 1.0 - t);
                }
            }
        }
    }
}

/// Places characters one after another, in ems.
fn line(font: &Font, text: &str, spacing: f32) -> Vec<Placed> {
    let mut x = 0.0;
    text.encode_utf16()
        .map(|ch| {
            let glyph = font.glyph(ch);
            let placed = Placed { ch, x, y: 0.0, glyph };
            x += placed.glyph.advance + spacing;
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

fn stamp(px: &mut [u32], w: usize, p: &Placed, shift: (f32, f32), size: f32, color: Rgb, opacity: f32) {
    let (top, bottom) = p.glyph.extent();
    if top > bottom || opacity <= 0.0 {
        return; // a space, or fully faded
    }
    // Only the block around the character is rasterised.
    let pad = 2.0 + size * 0.1;
    let (px_x, px_y) = (p.x + shift.0, p.y + shift.1);
    let (x0, y0) = ((px_x - pad).floor(), (px_y + top * size - 2.0).floor());
    let mw = (p.glyph.advance * size + 2.0 * pad).ceil() as usize + 1;
    let mut mask = Mask::new(mw, ((bottom - top) * size + 4.0).ceil() as usize + 1);
    mask.add(&p.glyph, px_x - x0, px_y - y0, size);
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
                assert!(line[0].glyph.advance > 0.3, "no text");
                assert!(line[0].x > left + 8.0 * scale);
                let last = line.last().unwrap();
                assert!(last.x + last.glyph.advance * size < right - 8.0 * scale);
            }
        }
        assert_eq!(date_text(&t, Some("en-GB")), "Wednesday, 30 September");
    }

    #[test]
    fn a_finished_change_looks_like_the_new_time() {
        use crate::glass::{Lens, BLUR};
        use crate::wallpaper::{Area, Scene};
        let at = |m| SYSTEMTIME { wYear: 2026, wMonth: 12, wDay: 24, wDayOfWeek: 4, wHour: 10, wMinute: m, wSecond: 0, wMilliseconds: 0 };
        let layout = Layout::new(1.0);
        let scene = Scene::from_fn(Area { x: 0, y: 0, w: 800, h: 600 }, BLUR, |x, y| [x, y, 0.5]);
        let glass = Glass::new(&Lens::new(layout), &scene, (100, 100));
        let [old, new] = [41, 42].map(|m| Face::new(&layout, &at(m), true, true));
        let paint = |face: &Face, from| {
            let mut px = vec![0u32; layout.w * layout.h];
            face.draw(&mut px, &glass, from);
            px
        };
        let near = |a: &[u32], b: &[u32]| {
            a.iter().zip(b).all(|(a, b)| [0, 8, 16, 24].iter().all(|s| (a >> s & 255).abs_diff(b >> s & 255) <= 2))
        };
        let inked = paint(&new, None).iter().zip(&glass.px).filter(|(a, b)| a != b).count();
        assert!(inked > 2000, "only {inked} pixels of text");
        assert!(!near(&paint(&new, None), &paint(&old, None)));
        assert!(near(&paint(&new, Some((&old, 0.0))), &paint(&old, None)), "starts as the old time");
        assert!(near(&paint(&new, Some((&old, 1.0))), &paint(&new, None)), "ends as the new time");
    }
}
