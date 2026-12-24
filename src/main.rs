//! The desktop widget. It sleeps until the minute changes, the wallpaper
//! changes, or the user touches it.
//!
//! Two windows: a hidden one that listens for Windows' messages, and the clock,
//! which belongs to the desktop so it stays behind apps and survives Win+D.

#![windows_subsystem = "windows"]

use clock_widget::clock::Face;
use clock_widget::glass::{Glass, Layout, Lens, BLUR};
use clock_widget::settings::{self, Settings};
use clock_widget::wallpaper::{themes_folder, Area, Loaded, Scene};
use clock_widget::wide;
use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::time::Instant;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::HiDpi::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_SCENE: u32 = WM_APP + 1;

const TIMER_MINUTE: usize = 1;
const TIMER_FADE: usize = 2;
const TIMER_SETTLE: usize = 3;
const TIMER_TRIM: usize = 4;
const TIMER_WALLPAPER: usize = 5;

/// Windows writes a new wallpaper in small steps. This long without another
/// step, it is worth a look; if it was too early, the next step starts it again.
const WALLPAPER_PAUSE: u32 = 40;
/// How often to look again while Windows is still writing the picture.
const WALLPAPER_TRIES: u32 = 18;

const FADE_SECONDS: f32 = 0.45;
const SIZES: [f32; 3] = [0.78, 1.0, 1.3];
/// Distance from the screen corner until the user moves the widget.
const CORNER_GAP: f32 = 36.0;

const CMD_SIZE: u32 = 10; // 10, 11, 12
const CMD_24H: u32 = 20;
const CMD_DATE: u32 = 21;
const CMD_LOCK: u32 = 22;
const CMD_STARTUP: u32 = 23;
const CMD_EXIT: u32 = 24;

struct App {
    hub: HWND,
    clock: HWND,
    settings: Settings,
    monitor: Area,
    layout: Layout,
    /// Top-left corner of the clock window on the screen.
    at: (i32, i32),
    glass: Option<Glass>,
    face: Option<Face>,
    /// The previous face and when it started to fade.
    fading: Option<(Face, Instant)>,
    drag: Option<Drag>,
    /// The wallpaper the glass was drawn from.
    signature: u64,
    request: usize,
    /// Looks in a row that found the new wallpaper unfinished.
    tries: u32,
}

/// What the wallpaper thread sends back.
struct Delivery {
    loaded: Loaded,
    lens: Option<Lens>,
}

struct Drag {
    /// From the cursor to the widget's centre.
    offset: (i32, i32),
    moved: bool,
    /// Kept only while dragging, so the glass can follow the hand.
    live: Option<(Lens, Scene)>,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

/// Runs `f` on the app. Skipped if Windows calls back while it is in use.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|app| app.try_borrow_mut().ok()?.as_mut().map(f))
}

impl App {
    /// Picks the monitor, size and position. Returns true if anything changed.
    unsafe fn arrange(&mut self) -> bool {
        let spot = self.settings.center.map_or(POINT { x: 0, y: 0 }, |c| POINT { x: c.0, y: c.1 });
        let near = if self.settings.center.is_some() { MONITOR_DEFAULTTONEAREST } else { MONITOR_DEFAULTTOPRIMARY };
        let handle = MonitorFromPoint(spot, near);
        let mut info: MONITORINFO = zeroed();
        info.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(handle, &mut info) == 0 {
            return false;
        }
        let (mut dpi, mut dpi_y) = (96u32, 96u32);
        GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        let zoom = dpi as f32 / 96.0;
        let layout = Layout::new(zoom * SIZES[self.settings.size as usize]);
        let monitor = Area::from(info.rcMonitor);
        let work = Area::from(info.rcWork);

        let (hw, hh) = ((layout.panel.0 / 2.0) as i32, (layout.panel.1 / 2.0) as i32);
        let gap = (CORNER_GAP * zoom) as i32;
        let (cx, cy) = self.settings.center.unwrap_or((work.x + work.w - gap - hw, work.y + gap + hh));
        // Always fully on the screen, even after a monitor is unplugged.
        let cx = cx.min(monitor.x + monitor.w - hw).max(monitor.x + hw);
        let cy = cy.min(monitor.y + monitor.h - hh).max(monitor.y + hh);
        let at = (cx - layout.w as i32 / 2, cy - layout.h as i32 / 2);

        let changed = (monitor, layout, at) != (self.monitor, self.layout, self.at);
        if layout != self.layout {
            self.glass = None; // wrong size now
            self.fading = None;
        }
        (self.monitor, self.layout, self.at) = (monitor, layout, at);
        changed
    }

    /// Reads the wallpaper on a separate thread; `WM_SCENE` brings the result.
    /// With `only_if_new`, nothing is drawn unless the wallpaper changed.
    unsafe fn request_scene(&mut self, only_if_new: bool) {
        self.request += 1;
        let (id, hub, monitor) = (self.request, self.hub as isize, self.monitor);
        let known = if only_if_new && self.glass.is_some() { self.signature } else { 0 };
        let wait = known != 0 && self.tries < WALLPAPER_TRIES;
        let layout = self.layout;
        let blur = BLUR * layout.scale;
        // While dragging, the glass can end up anywhere on the screen.
        let window = Area { x: self.at.0, y: self.at.1, w: layout.w as i32, h: layout.h as i32 };
        let focus = self.drag.is_none().then_some(window);
        let desktop = Area {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        };
        std::thread::spawn(move || {
            let loaded = Scene::load(monitor, desktop, blur, focus, known, wait);
            let lens = matches!(loaded, Loaded::New(_)).then(|| Lens::new(layout));
            let delivery = Box::into_raw(Box::new(Delivery { loaded, lens }));
            if PostMessageW(hub as HWND, WM_SCENE, id, delivery as LPARAM) == 0 {
                drop(Box::from_raw(delivery));
            }
        });
    }

    unsafe fn scene_ready(&mut self, id: usize, delivery: Delivery) {
        SetTimer(self.hub, TIMER_TRIM, 3000, None);
        if id != self.request {
            return; // a newer look is on its way
        }
        if matches!(delivery.loaded, Loaded::NotReady) {
            self.tries += 1;
            SetTimer(self.hub, TIMER_WALLPAPER, WALLPAPER_PAUSE, None);
            return;
        }
        self.tries = 0;
        let (Loaded::New(scene), Some(lens)) = (delivery.loaded, delivery.lens) else { return };
        if scene.area != self.monitor || *lens.layout() != self.layout {
            return;
        }
        self.signature = scene.signature;
        self.glass = Some(Glass::new(&lens, &scene, self.at));
        if let Some(drag) = &mut self.drag {
            drag.live = Some((lens, scene));
        }
        self.present();
    }

    /// Updates the time, and sets the timer for the next minute.
    unsafe fn tick(&mut self) {
        let mut now: SYSTEMTIME = zeroed();
        GetLocalTime(&mut now);
        let gone = now.wSecond as u32 * 1000 + now.wMilliseconds as u32;
        SetTimer(self.hub, TIMER_MINUTE, 60_000 - gone.min(59_999) + 20, None);

        let face = Face::new(&self.layout, &now, self.settings.h24, self.settings.show_date);
        let old = self.face.replace(face);
        let new = self.face.as_ref().unwrap();
        self.fading = None;
        match old {
            Some(old) if old.time == new.time && old.date == new.date => return,
            Some(old) if self.glass.is_some() && animations_on() => {
                self.fading = Some((old, Instant::now()));
                SetTimer(self.hub, TIMER_FADE, 15, None);
            }
            _ => {}
        }
        self.present();
    }

    /// Lays the text out again after a setting changed.
    unsafe fn refresh_face(&mut self) {
        self.face = None;
        self.tick();
    }

    /// Draws the clock and hands it to Windows, which keeps it on screen.
    unsafe fn present(&mut self) {
        let (Some(glass), Some(face)) = (&self.glass, &self.face) else { return };
        if self.clock.is_null() {
            return;
        }
        let (w, h) = (glass.layout.w, glass.layout.h);
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = w as i32;
        info.bmiHeader.biHeight = -(h as i32); // top row first
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() {
            return;
        }
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, w * h);
        let done = self.fading.as_ref().map(|(_, t)| t.elapsed().as_secs_f32() / FADE_SECONDS);
        match (&self.fading, done) {
            (Some((old, _)), Some(t)) if t < 1.0 => face.draw(px, glass, Some((old, t))),
            _ => {
                face.draw(px, glass, None);
                self.fading = None;
                KillTimer(self.hub, TIMER_FADE);
            }
        }
        let dc = CreateCompatibleDC(null_mut());
        let old = SelectObject(dc, bitmap as _);
        let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
        UpdateLayeredWindow(
            self.clock, null_mut(), &POINT { x: self.at.0, y: self.at.1 },
            &SIZE { cx: w as i32, cy: h as i32 }, dc, &POINT { x: 0, y: 0 }, 0, &blend, ULW_ALPHA,
        );
        SelectObject(dc, old);
        DeleteDC(dc);
        DeleteObject(bitmap as _);
    }

    unsafe fn drag_start(&mut self) {
        if self.settings.locked {
            return;
        }
        let mut p: POINT = zeroed();
        GetCursorPos(&mut p);
        let center = self.center();
        self.drag = Some(Drag { offset: (center.0 - p.x, center.1 - p.y), moved: false, live: None });
        SetCapture(self.clock);
        self.request_scene(false);
    }

    unsafe fn drag_move(&mut self) {
        let Some(drag) = &mut self.drag else { return };
        let mut p: POINT = zeroed();
        GetCursorPos(&mut p);
        self.settings.center = Some((p.x + drag.offset.0, p.y + drag.offset.1));
        drag.moved = true;
        let before = (self.monitor, self.layout);
        if !self.arrange() {
            return;
        }
        if before != (self.monitor, self.layout) {
            // Onto another monitor: other wallpaper, maybe another scaling.
            if let Some(drag) = &mut self.drag {
                drag.live = None;
            }
            self.refresh_face();
            self.request_scene(false);
        } else if let Some((lens, scene)) = self.drag.as_ref().and_then(|d| d.live.as_ref()) {
            self.glass = Some(Glass::new(lens, scene, self.at));
        }
        self.present();
    }

    unsafe fn drag_end(&mut self) {
        let Some(drag) = self.drag.take() else { return };
        if drag.moved {
            self.settings.center = Some(self.center());
            self.settings.save();
            if drag.live.is_none() {
                self.request_scene(false); // dropped before the wallpaper was read
            }
        }
        SetTimer(self.hub, TIMER_TRIM, 3000, None);
    }

    fn center(&self) -> (i32, i32) {
        (self.at.0 + self.layout.w as i32 / 2, self.at.1 + self.layout.h as i32 / 2)
    }

    unsafe fn command(&mut self, command: u32) {
        match command {
            CMD_SIZE..=12 => {
                self.settings.size = command - CMD_SIZE;
                self.arrange();
                self.refresh_face();
                self.request_scene(false);
            }
            CMD_24H => {
                self.settings.h24 = !self.settings.h24;
                self.refresh_face();
            }
            CMD_DATE => {
                self.settings.show_date = !self.settings.show_date;
                self.refresh_face();
            }
            CMD_LOCK => self.settings.locked = !self.settings.locked,
            CMD_STARTUP => return settings::set_start_with_windows(!settings::starts_with_windows()),
            _ => return,
        }
        self.settings.save();
    }
}

unsafe fn animations_on() -> bool {
    let mut on: BOOL = 1;
    SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, &mut on as *mut BOOL as _, 0);
    on != 0
}

unsafe fn show_menu(hub: HWND) {
    let Some(s) = with_app(|app| app.settings) else { return };
    let add = |menu: HMENU, id: u32, on: bool, text: &str| {
        AppendMenuW(menu, if on { MF_CHECKED } else { 0 }, id as usize, wide(text).as_ptr());
    };
    let sizes = CreatePopupMenu();
    for (i, name) in ["Small", "Medium", "Large"].iter().enumerate() {
        add(sizes, CMD_SIZE + i as u32, s.size == i as u32, name);
    }
    let menu = CreatePopupMenu();
    AppendMenuW(menu, MF_POPUP, sizes as usize, wide("Size").as_ptr());
    add(menu, CMD_24H, s.h24, "24-hour time");
    add(menu, CMD_DATE, s.show_date, "Show date");
    add(menu, CMD_LOCK, s.locked, "Lock position");
    add(menu, CMD_STARTUP, settings::starts_with_windows(), "Start with Windows");
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    add(menu, CMD_EXIT, false, "Exit");

    let mut p: POINT = zeroed();
    GetCursorPos(&mut p);
    SetForegroundWindow(hub); // or the menu would not close on a click elsewhere
    let chosen = TrackPopupMenuEx(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, hub, null());
    PostMessageW(hub, WM_NULL, 0, 0);
    DestroyMenu(menu);
    if chosen as u32 == CMD_EXIT {
        PostQuitMessage(0);
    } else {
        with_app(|app| app.command(chosen as u32));
    }
}

/// Creates the clock window as a child of the desktop's own window, in the
/// sense of ownership: always just above the wallpaper and icons.
unsafe fn create_clock() -> HWND {
    let desktop = FindWindowW(wide("Progman").as_ptr(), null());
    let clock = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        wide("ClockWidget").as_ptr(), wide("Clock Widget").as_ptr(), WS_POPUP,
        0, 0, 0, 0, desktop, null_mut(), GetModuleHandleW(null()), null(),
    );
    ShowWindow(clock, SW_SHOWNOACTIVATE);
    clock
}

unsafe extern "system" fn clock_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_WINDOWPOSCHANGING => {
            let pos = &mut *(l as *mut WINDOWPOS);
            pos.hwndInsertAfter = HWND_BOTTOM;
            pos.flags &= !SWP_NOZORDER;
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_LBUTTONDOWN => {
            with_app(|app| app.drag_start());
        }
        WM_MOUSEMOVE => {
            with_app(|app| app.drag_move());
        }
        WM_LBUTTONUP => {
            ReleaseCapture();
        }
        WM_CAPTURECHANGED => {
            with_app(|app| app.drag_end());
        }
        WM_RBUTTONUP => {
            if let Some(hub) = with_app(|app| app.hub) {
                show_menu(hub);
            }
        }
        WM_DESTROY => {
            // Explorer closed and took the clock with it; see `TaskbarCreated`.
            with_app(|app| app.clock = null_mut());
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

unsafe extern "system" fn hub_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    thread_local!(static EXPLORER_STARTED: u32 =
        unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) });
    let settle = || {
        SetTimer(hwnd, TIMER_SETTLE, 700, None);
    };
    match msg {
        WM_SCENE => {
            let delivery = *Box::from_raw(l as *mut Delivery);
            with_app(|app| app.scene_ready(w, delivery));
        }
        WM_TIMER => match w {
            TIMER_MINUTE => {
                with_app(|app| app.tick());
            }
            TIMER_FADE => {
                with_app(|app| app.present());
            }
            TIMER_WALLPAPER => {
                KillTimer(hwnd, w);
                with_app(|app| app.request_scene(true));
            }
            TIMER_SETTLE => {
                KillTimer(hwnd, w);
                with_app(|app| {
                    let moved = app.arrange();
                    app.refresh_face();
                    app.request_scene(!moved);
                });
            }
            _ => {
                // Hand back the memory that loading the wallpaper needed.
                KillTimer(hwnd, w);
                SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
            }
        },
        WM_TIMECHANGE => {
            with_app(|app| app.tick());
        }
        WM_POWERBROADCAST => {
            with_app(|app| app.tick()); // the timer stands still during sleep
            return 1;
        }
        WM_DISPLAYCHANGE | WM_SYSCOLORCHANGE => settle(),
        WM_SETTINGCHANGE => {
            // Stops at the first difference, so it never reads past the text.
            let text = l as *const u16;
            let region = !text.is_null()
                && wide("intl").iter().enumerate().all(|(i, c)| *text.add(i) == *c);
            if w as u32 == SPI_SETDESKWALLPAPER {
                SetTimer(hwnd, TIMER_WALLPAPER, WALLPAPER_PAUSE, None);
            }
            if w as u32 == SPI_SETWORKAREA || region {
                settle();
            }
        }
        WM_CLOSE => PostQuitMessage(0),
        _ if msg == EXPLORER_STARTED.with(|m| *m) => {
            let old = with_app(|app| app.clock).unwrap_or(null_mut());
            if !old.is_null() {
                DestroyWindow(old);
            }
            let new = create_clock();
            with_app(|app| {
                app.clock = new;
                app.present();
            });
            settle();
        }
        _ => return DefWindowProcW(hwnd, msg, w, l),
    }
    0
}

/// Lets the right-click menu follow Windows' dark mode. Undocumented, so it is
/// looked up by number and skipped if missing; the menu is then light.
unsafe fn allow_dark_menu() {
    let theme = LoadLibraryExW(wide("uxtheme.dll").as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
    if !theme.is_null() {
        if let Some(f) = GetProcAddress(theme, 135 as *const u8) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(1); // follow the system
        }
    }
}

fn main() {
    unsafe {
        CreateMutexW(null(), 0, wide("ClockWidget.SingleInstance").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        allow_dark_menu();

        let (hub_name, clock_name) = (wide("ClockWidgetHub"), wide("ClockWidget"));
        let mut class: WNDCLASSW = zeroed();
        class.hInstance = GetModuleHandleW(null());
        class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        class.lpfnWndProc = Some(hub_proc);
        class.lpszClassName = hub_name.as_ptr();
        RegisterClassW(&class);
        class.lpfnWndProc = Some(clock_proc);
        class.lpszClassName = clock_name.as_ptr();
        RegisterClassW(&class);

        let hub = CreateWindowExW(
            WS_EX_TOOLWINDOW, hub_name.as_ptr(), clock_name.as_ptr(), WS_POPUP,
            0, 0, 0, 0, null_mut(), null_mut(), class.hInstance, null(),
        );
        let mut app = App {
            hub,
            clock: create_clock(),
            settings: Settings::load(),
            monitor: Area { x: 0, y: 0, w: 0, h: 0 },
            layout: Layout::new(1.0),
            at: (0, 0),
            glass: None,
            face: None,
            fading: None,
            drag: None,
            signature: 0,
            request: 0,
            tries: 0,
        };
        app.arrange();
        app.tick();
        app.request_scene(false);
        APP.with(|slot| *slot.borrow_mut() = Some(app));

        // Windows rewrites this folder on every wallpaper change, slideshows
        // included, so waiting on it needs no polling.
        let folder = wide(&themes_folder().to_string_lossy());
        let watch = FindFirstChangeNotificationW(
            folder.as_ptr(), 0, FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_FILE_NAME,
        );
        let watches = (watch != INVALID_HANDLE_VALUE) as u32;
        let mut msg: MSG = zeroed();
        'run: loop {
            let woke = MsgWaitForMultipleObjectsEx(watches, &watch, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if watches == 1 && woke == WAIT_OBJECT_0 {
                FindNextChangeNotification(watch);
                SetTimer(hub, TIMER_WALLPAPER, WALLPAPER_PAUSE, None);
            }
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                DispatchMessageW(&msg);
            }
        }
        let clock = with_app(|app| app.clock).unwrap_or(null_mut());
        DestroyWindow(clock);
    }
}
