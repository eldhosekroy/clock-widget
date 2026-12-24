//! Clock Widget: everything except the window itself lives here, so the
//! `preview` example can draw the same clock without a desktop.

pub mod clock;
pub mod color;
pub mod glass;
pub mod settings;
pub mod text;
pub mod wallpaper;

/// UTF-16, NUL-terminated copy of `s` for Win32 calls.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}
