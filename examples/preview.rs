//! Draws the widget over any picture and saves a PNG, without opening a window.
//!
//! cargo run --release --example preview -- <picture | dawn | forest | paper> out.png [hour minute]

use clock_widget::clock::Face;
use clock_widget::color::{mix, Rgb};
use clock_widget::glass::{Glass, Layout, Lens, BLUR};
use clock_widget::wallpaper::{Area, Fit, Scene};
use windows_sys::Win32::Foundation::SYSTEMTIME;

const SCALE: f32 = 1.5;
const SCREEN: Area = Area { x: 0, y: 0, w: 1920, h: 1200 };
const SHOT: (usize, usize) = (760, 460);

fn scene(name: &str, blur: f32) -> Scene {
    let wave = |x: f32, y: f32, k: f32| ((x * 7.0 + (y * 5.0 + k).sin() * 1.6).sin() * 0.5 + 0.5).powi(2);
    let paint: fn(f32, f32, f32) -> Rgb = match name {
        "dawn" => |x, y, w| mix(mix([0.10, 0.10, 0.32], [0.98, 0.55, 0.42], y), [0.75, 0.30, 0.62], w * (0.4 + 0.3 * x)),
        "forest" => |x, y, w| mix(mix([0.03, 0.12, 0.11], [0.10, 0.34, 0.24], y), [0.55, 0.78, 0.42], w * 0.6 * x),
        "paper" => |x, y, w| mix(mix([0.97, 0.94, 0.89], [0.90, 0.82, 0.76], y), [0.72, 0.82, 0.90], w * (1.0 - x * 0.5)),
        path => return Scene::from_file(path, Fit::Fill, SCREEN, blur).expect("can't read the picture"),
    };
    Scene::from_fn(SCREEN, blur, |x, y| paint(x, y, wave(x, y, 0.8)))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [name, out, rest @ ..] = &args[..] else { panic!("usage: preview <picture> <out.png> [hour minute]") };
    let number = |i: usize, or: u16| rest.get(i).map_or(or, |v| v.parse().expect("a number"));
    let now = SYSTEMTIME {
        wYear: 2026, wMonth: 12, wDayOfWeek: 4, wDay: 24,
        wHour: number(0, 10), wMinute: number(1, 42), wSecond: 0, wMilliseconds: 0,
    };
    let layout = Layout::new(SCALE);
    let at = ((SCREEN.w - layout.w as i32) / 2, (SCREEN.h - layout.h as i32) / 2);
    let glass = Glass::new(&Lens::new(layout), &scene(name, BLUR * SCALE), at);
    let mut px = vec![0u32; layout.w * layout.h];
    Face::new(&layout, &now, true, true).draw(&mut px, &glass, None);
    println!("{name}: {:?}", glass.palette);

    let back = scene(name, 0.0);
    let (left, top) = ((SCREEN.w as usize - SHOT.0) / 2, (SCREEN.h as usize - SHOT.1) / 2);
    let mut rows = Vec::with_capacity((SHOT.0 * 3 + 1) * SHOT.1);
    for y in top..top + SHOT.1 {
        rows.push(0);
        for x in left..left + SHOT.0 {
            let (wx, wy) = (x as i32 - at.0, y as i32 - at.1);
            let inside = wx >= 0 && wy >= 0 && (wx as usize) < layout.w && (wy as usize) < layout.h;
            let p = if inside { px[wy as usize * layout.w + wx as usize] } else { 0 };
            let keep = 1.0 - (p >> 24) as f32 / 255.0;
            for c in 0..3 {
                let v = back.sample(x as f32 + 0.5, y as f32 + 0.5, c) * 255.0 * keep;
                rows.push((v + (p >> (16 - 8 * c) & 255) as f32).min(255.0) as u8);
            }
        }
    }
    std::fs::write(out, png(SHOT.0 as u32, SHOT.1 as u32, &rows)).expect("can't write the PNG");
}

/// A valid but uncompressed PNG; enough for a preview.
fn png(w: u32, h: u32, rows: &[u8]) -> Vec<u8> {
    let mut data = vec![0x78, 1];
    let blocks = rows.chunks(65535).count();
    for (i, block) in rows.chunks(65535).enumerate() {
        data.push((i + 1 == blocks) as u8);
        data.extend((block.len() as u16).to_le_bytes());
        data.extend((!(block.len() as u16)).to_le_bytes());
        data.extend(block);
    }
    let (a, b) = rows.iter().fold((1u32, 0u32), |(a, b), v| {
        let a = (a + *v as u32) % 65521;
        (a, (b + a) % 65521)
    });
    data.extend((b << 16 | a).to_be_bytes());

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut head = Vec::new();
    head.extend(w.to_be_bytes());
    head.extend(h.to_be_bytes());
    head.extend([8, 2, 0, 0, 0]);
    for (kind, body) in [(b"IHDR", &head), (b"IDAT", &data), (b"IEND", &Vec::new())] {
        out.extend((body.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend(kind);
        out.extend(body);
        let crc = !out[start..].iter().fold(!0u32, |crc, v| {
            (0..8).fold(crc ^ *v as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 })
        });
        out.extend(crc.to_be_bytes());
    }
    out
}
