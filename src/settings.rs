//! The few things the widget remembers, kept in the user's registry.

use crate::wide;
use std::mem::size_of_val;
use std::ptr::null_mut;
use windows_sys::Win32::System::Registry::*;

const KEY: &str = r"Software\ClockWidget";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "ClockWidget";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// 0 = small, 1 = medium, 2 = large.
    pub size: u32,
    pub h24: bool,
    pub show_date: bool,
    pub locked: bool,
    /// Centre of the widget on the screen, once the user has moved it.
    pub center: Option<(i32, i32)>,
}

impl Settings {
    pub fn load() -> Settings {
        Settings {
            size: read("Size").unwrap_or(1).min(2),
            h24: read("Hour24").map_or_else(crate::clock::system_uses_24h, |v| v != 0),
            show_date: read("ShowDate").map_or(true, |v| v != 0),
            locked: read("Locked").is_some_and(|v| v != 0),
            center: read("X").zip(read("Y")).map(|(x, y)| (x as i32, y as i32)),
        }
    }

    pub fn save(&self) {
        write("Size", self.size);
        write("Hour24", self.h24 as u32);
        write("ShowDate", self.show_date as u32);
        write("Locked", self.locked as u32);
        if let Some((x, y)) = self.center {
            write("X", x as u32);
            write("Y", y as u32);
        }
    }
}

fn read(name: &str) -> Option<u32> {
    let (mut value, mut size) = (0u32, 4u32);
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, wide(KEY).as_ptr(), wide(name).as_ptr(), RRF_RT_REG_DWORD,
            null_mut(), &mut value as *mut u32 as _, &mut size,
        )
    };
    (ok == 0).then_some(value)
}

fn write(name: &str, value: u32) {
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER, wide(KEY).as_ptr(), wide(name).as_ptr(), REG_DWORD,
            &value as *const u32 as _, 4,
        );
    }
}

/// Whether Windows starts the widget at sign-in.
pub fn starts_with_windows() -> bool {
    startup_line(RUN_KEY).is_some()
}

pub fn set_start_with_windows(on: bool) {
    set_startup(RUN_KEY, on);
}

fn startup_line(key: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER, wide(key).as_ptr(), wide(RUN_NAME).as_ptr(), RRF_RT_REG_SZ,
            null_mut(), buf.as_mut_ptr() as _, &mut size,
        )
    };
    (ok == 0).then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
}

fn set_startup(key: &str, on: bool) {
    let (key, name) = (wide(key), wide(RUN_NAME));
    unsafe {
        if !on {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr());
        } else if let Ok(exe) = std::env::current_exe() {
            let line = wide(&format!("\"{}\"", exe.display()));
            RegSetKeyValueW(
                HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr(), REG_SZ,
                line.as_ptr() as _, line.len() as u32 * 2,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_switch_writes_and_removes_its_entry() {
        // A key of its own, so the user's real startup list is never touched.
        const TEST_KEY: &str = r"Software\ClockWidgetTest";
        set_startup(TEST_KEY, true);
        let exe = std::env::current_exe().unwrap();
        assert_eq!(startup_line(TEST_KEY), Some(format!("\"{}\"", exe.display())));
        set_startup(TEST_KEY, false);
        assert_eq!(startup_line(TEST_KEY), None);
        unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(TEST_KEY).as_ptr()) };
    }
}
