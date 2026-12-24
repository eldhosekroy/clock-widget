//! Finds the current wallpaper and turns it into a `Scene`: a small, softly
//! blurred copy of what is on the monitor, used as the light behind the glass.
//!
//! Runs on a short-lived thread. Everything it loads is freed afterwards.

use crate::color::{Accent, Rgb};
use crate::wide;
use std::ffi::c_void;
use std::hash::{Hash, Hasher};
use std::mem::size_of_val;
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{GENERIC_READ, RECT};
use windows_sys::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED,
};
use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_BINARY};

#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl From<RECT> for Area {
    fn from(r: RECT) -> Area {
        Area { x: r.left, y: r.top, w: r.right - r.left, h: r.bottom - r.top }
    }
}

/// The scene is stored at half size: it is blurred, so nothing is lost.
const SHRINK: i32 = 2;

pub struct Scene {
    pub area: Area,
    pub accent: Accent,
    /// Changes whenever the wallpaper or how it is shown changes.
    pub signature: u64,
    w: usize,
    h: usize,
    px: Vec<[u16; 3]>, // R, G, B as 8.8 fixed point
}

/// How Windows fits the picture to the screen (`DESKTOP_WALLPAPER_POSITION`).
#[derive(Clone, Copy, Debug, PartialEq, Hash)]
pub enum Fit {
    Center,
    Tile,
    Stretch,
    Fit,
    Fill,
    Span,
}

/// Where the whole picture lands, in screen pixels. It may overhang the screen.
pub fn place(fit: Fit, img: (i32, i32), monitor: Area, desktop: Area) -> Area {
    let on = if fit == Fit::Span { desktop } else { monitor };
    let (iw, ih) = (img.0.max(1) as f64, img.1.max(1) as f64);
    let (sx, sy) = (on.w as f64 / iw, on.h as f64 / ih);
    let (w, h) = match fit {
        Fit::Tile => return Area { x: on.x, y: on.y, w: img.0, h: img.1 },
        Fit::Center => (iw, ih),
        Fit::Stretch => (on.w as f64, on.h as f64),
        Fit::Fit => (iw * sx.min(sy), ih * sx.min(sy)),
        Fit::Fill | Fit::Span => (iw * sx.max(sy), ih * sx.max(sy)),
    };
    let (w, h) = (w.round() as i32, h.round() as i32);
    Area { x: on.x + (on.w - w) / 2, y: on.y + (on.h - h) / 2, w, h }
}

/// What reading the wallpaper led to.
pub enum Loaded {
    New(Scene),
    /// Still the wallpaper that is already drawn.
    Same,
    /// Windows is still writing the new picture; try again shortly.
    NotReady,
}

struct Picture {
    w: i32,
    h: i32,
    px: Vec<u8>, // B, G, R, x
}

impl Scene {
    /// Reads the wallpaper shown on `monitor`, unless its signature is `known`.
    /// Only `focus` is blurred, or everything if it is `None`. With `wait`, a
    /// picture that Windows has not finished is reported instead of guessed.
    pub fn load(monitor: Area, desktop: Area, blur: f32, focus: Option<Area>, known: u64, wait: bool) -> Loaded {
        unsafe {
            let com = CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
            let current = Current::read(monitor);
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            (&current.path, current.fit, current.color.map(f32::to_bits), monitor, desktop, blur.to_bits())
                .hash(&mut hash);
            if current.is_copy {
                // Windows rewrites its copy several times per change, so its
                // date says little. The content does.
                std::fs::read(&current.path).ok().hash(&mut hash);
            } else if let Ok(meta) = std::fs::metadata(&current.path) {
                (meta.len(), meta.modified().ok()).hash(&mut hash);
            }
            let signature = hash.finish();
            let unfinished = wait && current.copy_missing;
            let loaded = if unfinished {
                Loaded::NotReady
            } else if signature == known {
                Loaded::Same
            } else {
                let mut scene = Scene::solid(monitor, current.color);
                let drawn = current.path.is_empty() || scene.draw_picture(&current.path, current.fit, desktop);
                if wait && !drawn {
                    Loaded::NotReady
                } else {
                    scene.finish(blur, focus);
                    scene.signature = signature;
                    Loaded::New(scene)
                }
            };
            if com >= 0 {
                CoUninitialize();
            }
            loaded
        }
    }

    /// Loads a given picture as if it were the wallpaper (used by the preview).
    pub fn from_file(path: &str, fit: Fit, monitor: Area, blur: f32) -> Option<Scene> {
        unsafe {
            let com = CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
            let mut scene = Scene::solid(monitor, [0.0; 3]);
            let ok = scene.draw_picture(path, fit, monitor);
            if com >= 0 {
                CoUninitialize();
            }
            scene.finish(blur, None);
            ok.then_some(scene)
        }
    }

    /// Builds a scene from a function of screen position (0..1, 0..1).
    pub fn from_fn(monitor: Area, blur: f32, f: impl Fn(f32, f32) -> Rgb) -> Scene {
        let mut scene = Scene::solid(monitor, [0.0; 3]);
        let (w, h) = (scene.w, scene.h);
        for (i, p) in scene.px.iter_mut().enumerate() {
            *p = f((i % w) as f32 / w as f32, (i / w) as f32 / h as f32).map(to_fixed);
        }
        scene.finish(blur, None);
        scene
    }

    fn solid(area: Area, color: Rgb) -> Scene {
        let w = (area.w / SHRINK).max(1) as usize;
        let h = (area.h / SHRINK).max(1) as usize;
        Scene {
            area,
            accent: Accent { hue: 0.0, strength: 0.0 },
            signature: 0,
            w,
            h,
            px: vec![color.map(to_fixed); w * h],
        }
    }

    unsafe fn draw_picture(&mut self, path: &str, fit: Fit, desktop: Area) -> bool {
        let area = self.area;
        let target = |size| {
            let p = place(fit, size, area, desktop);
            ((p.w / SHRINK).max(1), (p.h / SHRINK).max(1))
        };
        let Some((full, pic)) = decode(path, target) else { return false };
        let at = place(fit, full, area, desktop);
        let (ox, oy) = ((at.x - area.x) / SHRINK, (at.y - area.y) / SHRINK);
        for y in 0..self.h as i32 {
            for x in 0..self.w as i32 {
                let (mut sx, mut sy) = (x - ox, y - oy);
                if fit == Fit::Tile {
                    (sx, sy) = (sx.rem_euclid(pic.w), sy.rem_euclid(pic.h));
                } else if matches!(fit, Fit::Center | Fit::Fit) {
                    if sx < 0 || sy < 0 || sx >= pic.w || sy >= pic.h {
                        continue; // background colour shows here
                    }
                } else {
                    // Rounding can leave a one-pixel gap at the edge.
                    (sx, sy) = (sx.clamp(0, pic.w - 1), sy.clamp(0, pic.h - 1));
                }
                let i = (sy * pic.w + sx) as usize * 4;
                self.px[y as usize * self.w + x as usize] =
                    [pic.px[i + 2], pic.px[i + 1], pic.px[i]].map(|v| (v as u16) << 8);
            }
        }
        true
    }

    fn finish(&mut self, blur: f32, focus: Option<Area>) {
        // About ten thousand evenly spread pixels are plenty to find the hue.
        let step = (self.px.len() / 10_000).max(1) | 1;
        self.accent = Accent::from_pixels(self.px.iter().step_by(step).map(|p| to_rgb(*p)));
        // Three box blurs in a row look the same as one Gaussian blur.
        let sigma = blur / SHRINK as f32;
        let radius = (((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0).round() as usize;
        if radius == 0 {
            return;
        }
        // Each pass reaches `radius` further, so this much around the focus is
        // needed for it to come out the same as blurring everything.
        let reach = 3 * radius as i32 + 2;
        let range = |from: i32, length: i32, n: usize| {
            let end = ((from + length) / SHRINK + reach).clamp(1, n as i32) as usize;
            (((from / SHRINK - reach).max(0) as usize).min(end - 1), end)
        };
        let on = focus.unwrap_or(self.area);
        let (x0, x1) = range(on.x - self.area.x, on.w, self.w);
        let (y0, y1) = range(on.y - self.area.y, on.h, self.h);
        let mut line = vec![[0u16; 3]; self.w.max(self.h)];
        for _ in 0..3 {
            for y in y0..y1 {
                box_blur(&mut self.px, y * self.w + x0, 1, x1 - x0, radius, &mut line);
            }
            for x in x0..x1 {
                box_blur(&mut self.px, y0 * self.w + x, self.w, y1 - y0, radius, &mut line);
            }
        }
    }

    /// Colour at a screen position, smoothly interpolated. One channel only,
    /// so the glass can bend red, green and blue by different amounts.
    #[inline]
    pub fn sample(&self, x: f32, y: f32, channel: usize) -> f32 {
        let fx = ((x - self.area.x as f32) / SHRINK as f32 - 0.5).clamp(0.0, (self.w - 1) as f32);
        let fy = ((y - self.area.y as f32) / SHRINK as f32 - 0.5).clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (fx as usize, fy as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
        let at = |x: usize, y: usize| self.px[y * self.w + x][channel] as f32;
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * tx;
        let low = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * tx;
        (top + (low - top) * ty) / 65280.0
    }
}

fn to_fixed(v: f32) -> u16 {
    (v.clamp(0.0, 1.0) * 65280.0) as u16
}

fn to_rgb(p: [u16; 3]) -> Rgb {
    p.map(|v| v as f32 / 65280.0)
}

fn box_blur(px: &mut [[u16; 3]], start: usize, step: usize, n: usize, r: usize, line: &mut [[u16; 3]]) {
    for i in 0..n {
        line[i] = px[start + i * step];
    }
    let width = (2 * r + 1) as u32;
    let at = |i: isize| line[i.clamp(0, n as isize - 1) as usize];
    let mut sum = [0u32; 3];
    for i in -(r as isize)..=r as isize {
        let p = at(i);
        for c in 0..3 {
            sum[c] += p[c] as u32;
        }
    }
    for i in 0..n as isize {
        let (add, sub) = (at(i + r as isize + 1), at(i - r as isize));
        let out = &mut px[start + i as usize * step];
        for c in 0..3 {
            out[c] = ((sum[c] + width / 2) / width) as u16;
            sum[c] = sum[c] + add[c] as u32 - sub[c] as u32;
        }
    }
}

// ---------------------------------------------------------------------------
// Windows COM: which wallpaper is showing, and decoding the picture.
// Only a few methods are needed, so they are called by their vtable position.

struct Com(*mut c_void);

impl Com {
    unsafe fn create(class: &GUID, interface: &GUID) -> Option<Com> {
        let mut p = null_mut();
        let ok = CoCreateInstance(class, null_mut(), CLSCTX_ALL, interface, &mut p) >= 0;
        (ok && !p.is_null()).then_some(Com(p))
    }
    unsafe fn method(&self, index: usize) -> *const c_void {
        *(*(self.0 as *const *const *const c_void)).add(index)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe {
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(self.method(2));
            release(self.0);
        }
    }
}

macro_rules! call {
    ($obj:expr, $index:expr $(, $arg:expr => $ty:ty)*) => {{
        let f: unsafe extern "system" fn(*mut c_void $(, $ty)*) -> i32 =
            std::mem::transmute($obj.method($index));
        f($obj.0 $(, $arg)*) >= 0
    }};
}

const DESKTOP_WALLPAPER: GUID = GUID::from_u128(0xc2cf3110_460e_4fc1_b9d0_8a1c0c9cc4bd);
const IDESKTOP_WALLPAPER: GUID = GUID::from_u128(0xb92b56a9_8b55_4e14_9a89_0199bbb6f93b);
const WIC_FACTORY: GUID = GUID::from_u128(0xcacaf262_9370_4615_a13b_9f5539da4c0a);
const IWIC_FACTORY: GUID = GUID::from_u128(0xec5ec8a9_c395_4314_9c77_54d7a935ff70);
const FORMAT_32BPP_BGR: GUID = GUID::from_u128(0x6fddc324_4e03_4bfe_b185_3d77768dc90e);

struct Current {
    path: String,
    is_copy: bool,
    /// Windows makes a copy of this kind of wallpaper, but it isn't there (yet).
    copy_missing: bool,
    fit: Fit,
    color: Rgb,
}

impl Current {
    unsafe fn read(monitor: Area) -> Current {
        let mut now = Current { path: String::new(), is_copy: false, copy_missing: false, fit: Fit::Fill, color: [0.0; 3] };
        let Some(desktop) = Com::create(&DESKTOP_WALLPAPER, &IDESKTOP_WALLPAPER) else {
            now.path = transcoded();
            return now;
        };
        let mut position = 4i32;
        let _ = call!(desktop, 11, &mut position => *mut i32);
        now.fit = match position {
            0 => Fit::Center,
            1 => Fit::Tile,
            2 => Fit::Stretch,
            3 => Fit::Fit,
            5 => Fit::Span,
            _ => Fit::Fill,
        };
        let mut color = 0u32;
        let _ = call!(desktop, 9, &mut color => *mut u32);
        now.color = [color, color >> 8, color >> 16].map(|c| (c & 255) as f32 / 255.0);

        let mut count = 0u32;
        let _ = call!(desktop, 6, &mut count => *mut u32);
        for i in 0..count {
            let mut id: *mut u16 = null_mut();
            if !call!(desktop, 5, i => u32, &mut id => *mut *mut u16) || id.is_null() {
                continue;
            }
            let mut rect: RECT = std::mem::zeroed();
            let mut path: *mut u16 = null_mut();
            if call!(desktop, 7, id => *const u16, &mut rect => *mut RECT)
                && Area::from(rect) == monitor
                && call!(desktop, 4, id => *const u16, &mut path => *mut *mut u16)
            {
                now.path = take_string(path);
            }
            CoTaskMemFree(id as _);
        }
        if now.path.is_empty() {
            // Same picture on every monitor, or a plain colour (stays empty).
            let mut path: *mut u16 = null_mut();
            if call!(desktop, 4, null() => *const u16, &mut path => *mut *mut u16) {
                now.path = take_string(path);
            }
        }
        // Windows keeps a JPEG copy, much quicker to read than a large original.
        // Centred and tiled pictures need their true size, so they are left alone.
        if !matches!(now.fit, Fit::Center | Fit::Tile) {
            if let Some(copy) = windows_copy(&now.path) {
                (now.path, now.is_copy) = (copy, true);
            } else {
                now.copy_missing = !now.path.is_empty();
            }
        }
        // The original may be gone (deleted, unplugged).
        if !now.path.is_empty() && !std::path::Path::new(&now.path).is_file() {
            now.path = transcoded();
        }
        now
    }
}

/// Finds Windows' copy of the picture at `path`. The registry records which
/// picture each copy was made from; anything unexpected there means `None`.
fn windows_copy(path: &str) -> Option<String> {
    let copies = [("TranscodedImageCache".to_string(), "TranscodedWallpaper".to_string())]
        .into_iter()
        .chain((0..8).map(|i| (format!("TranscodedImageCache_{i:03}"), format!("Transcoded_{i:03}"))));
    for (record, file) in copies {
        let mut data = [0u16; 1024];
        let mut size = size_of_val(&data) as u32;
        let found = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER, wide(r"Control Panel\Desktop").as_ptr(), wide(&record).as_ptr(),
                RRF_RT_REG_BINARY, null_mut(), data.as_mut_ptr() as _, &mut size,
            ) == 0
        };
        // 24 bytes of sizes and dates, then the path.
        let source = data[12..].split(|c| *c == 0).next().unwrap_or(&[]);
        let copy = themes_folder().join(file);
        if found && !path.is_empty() && String::from_utf16_lossy(source) == path && copy.is_file() {
            return Some(copy.to_string_lossy().into_owned());
        }
    }
    None
}

/// Windows' own copy of the current wallpaper.
fn transcoded() -> String {
    let mut path = themes_folder();
    path.push("TranscodedWallpaper");
    path.to_string_lossy().into_owned()
}

/// Windows rewrites files here whenever the wallpaper changes.
pub fn themes_folder() -> std::path::PathBuf {
    let roaming = std::env::var_os("APPDATA").unwrap_or_default();
    std::path::PathBuf::from(roaming).join(r"Microsoft\Windows\Themes")
}

unsafe fn take_string(p: *mut u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let len = (0..).take_while(|&i| *p.add(i) != 0).count();
    let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
    CoTaskMemFree(p as _);
    s
}

/// Decodes a picture straight to the size `target` asks for. Windows' decoder
/// shrinks while it reads, so a huge photo never sits in memory at full size.
/// Returns the picture's own size too.
unsafe fn decode(path: &str, target: impl Fn((i32, i32)) -> (i32, i32)) -> Option<((i32, i32), Picture)> {
    let factory = Com::create(&WIC_FACTORY, &IWIC_FACTORY)?;
    let mut p = null_mut();
    call!(factory, 3, wide(path).as_ptr() => *const u16, null() => *const GUID,
        GENERIC_READ => u32, 0 => i32, &mut p => *mut *mut c_void).then_some(())?;
    let decoder = Com(p);
    call!(decoder, 13, 0 => u32, &mut p => *mut *mut c_void).then_some(())?;
    let frame = Com(p);
    let (mut w, mut h) = (0u32, 0u32);
    call!(frame, 3, &mut w => *mut u32, &mut h => *mut u32).then_some(())?;

    let turn = orientation(&frame);
    let sideways = turn >= 5;
    let full = if sideways { (h as i32, w as i32) } else { (w as i32, h as i32) };
    let (tw, th) = target(full);
    let (sw, sh) = if sideways { (th, tw) } else { (tw, th) };

    call!(factory, 11, &mut p => *mut *mut c_void).then_some(())?;
    let scaler = Com(p);
    call!(scaler, 8, frame.0 => *mut c_void, sw as u32 => u32, sh as u32 => u32, 3 => i32)
        .then_some(())?;
    call!(factory, 10, &mut p => *mut *mut c_void).then_some(())?;
    let converter = Com(p);
    call!(converter, 8, scaler.0 => *mut c_void, &FORMAT_32BPP_BGR => *const GUID, 0 => i32,
        null_mut() => *mut c_void, 0.0 => f64, 0 => i32).then_some(())?;
    let mut px = vec![0u8; sw as usize * sh as usize * 4];
    call!(converter, 7, null() => *const c_void, sw as u32 * 4 => u32, px.len() as u32 => u32,
        px.as_mut_ptr() => *mut u8).then_some(())?;
    Some((full, upright(Picture { w: sw, h: sh, px }, turn)))
}

/// EXIF orientation (1 = upright). Phone photos are often stored rotated.
unsafe fn orientation(frame: &Com) -> u16 {
    let mut p = null_mut();
    if !call!(frame, 8, &mut p => *mut *mut c_void) || p.is_null() {
        return 1;
    }
    let reader = Com(p);
    // A PROPVARIANT: the type is in the first two bytes, the value starts at byte 8.
    let mut value = [0u64; 3];
    let name = wide("/app1/ifd/{ushort=274}");
    let found = call!(reader, 5, name.as_ptr() => *const u16, value.as_mut_ptr() => *mut u64);
    const VT_UI2: u16 = 18;
    match (found && value[0] as u16 == VT_UI2, value[1] as u16) {
        (true, turn @ 1..=8) => turn,
        _ => 1,
    }
}

fn upright(p: Picture, turn: u16) -> Picture {
    if turn == 1 {
        return p;
    }
    let (w, h) = if turn >= 5 { (p.h, p.w) } else { (p.w, p.h) };
    let mut px = Vec::with_capacity(p.px.len());
    for y in 0..h {
        for x in 0..w {
            let (sx, sy) = match turn {
                2 => (p.w - 1 - x, y),
                3 => (p.w - 1 - x, p.h - 1 - y),
                4 => (x, p.h - 1 - y),
                5 => (y, x),
                6 => (y, p.h - 1 - x),
                7 => (p.w - 1 - y, p.h - 1 - x),
                _ => (p.w - 1 - y, x),
            };
            let i = (sy * p.w + sx) as usize * 4;
            px.extend_from_slice(&p.px[i..i + 4]);
        }
    }
    Picture { w, h, px }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Area = Area { x: 0, y: 0, w: 1920, h: 1200 };

    #[test]
    fn placement_matches_windows() {
        let desk = Area { x: -1920, y: 0, w: 3840, h: 1200 };
        let at = |fit, img| place(fit, img, MON, desk);
        assert_eq!(at(Fit::Fill, (3840, 2160)), Area { x: -106, y: 0, w: 2133, h: 1200 });
        assert_eq!(at(Fit::Fit, (3840, 2160)), Area { x: 0, y: 60, w: 1920, h: 1080 });
        assert_eq!(at(Fit::Stretch, (100, 100)), MON);
        assert_eq!(at(Fit::Center, (100, 100)), Area { x: 910, y: 550, w: 100, h: 100 });
        assert_eq!(at(Fit::Span, (3840, 1200)), desk);
    }

    #[test]
    fn blur_keeps_flat_colour_and_evens_out_edges() {
        let flat = Scene::from_fn(MON, 12.0, |_, _| [0.25, 0.5, 0.75]);
        assert!((flat.sample(900.0, 600.0, 1) - 0.5).abs() < 0.002);
        let edge = Scene::from_fn(MON, 12.0, |x, _| [if x < 0.5 { 0.0 } else { 1.0 }; 3]);
        assert!((edge.sample(960.0, 600.0, 0) - 0.5).abs() < 0.06);
        assert!(edge.sample(800.0, 600.0, 0) < 0.01);
    }

    #[test]
    fn blurring_only_the_focus_gives_the_same_result() {
        let paint = |x: f32, y: f32| [(x * 90.0).sin().abs(), (y * 70.0).cos().abs(), x * y];
        let whole = Scene::from_fn(MON, 12.0, paint);
        for (x, y) in [(764, -19), (0, 0), (1700, 1100)] {
            let focus = Area { x, y, w: 407, h: 229 };
            let mut part = Scene::from_fn(MON, 0.0, paint);
            part.finish(12.0, Some(focus));
            for i in 0..200 {
                let at = (x as f32 + (i * 37 % 407) as f32, y as f32 + (i * 53 % 229) as f32);
                for c in 0..3 {
                    assert_eq!(part.sample(at.0, at.1, c), whole.sample(at.0, at.1, c), "{at:?}");
                }
            }
        }
    }

    #[test]
    fn rotated_photos_are_turned_upright() {
        // 2x1 picture: pixel values 1, 2. Orientation 6 = rotate 90° clockwise.
        let p = Picture { w: 2, h: 1, px: vec![1, 0, 0, 0, 2, 0, 0, 0] };
        let q = upright(p, 6);
        assert_eq!((q.w, q.h, q.px[0], q.px[4]), (1, 2, 1, 2));
        let p = Picture { w: 1, h: 2, px: vec![1, 0, 0, 0, 2, 0, 0, 0] };
        let q = upright(p, 6);
        assert_eq!((q.w, q.h, q.px[0], q.px[4]), (2, 1, 2, 1));
    }
}
