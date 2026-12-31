#![windows_subsystem = "windows"]
mod any_gpu;
mod sensors;
mod theme;
mod ui;

use std::path::PathBuf;
use windows::core::{w, GUID, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const NAME: PCWSTR = w!("Vitals by Bori3Design");
const CLASS: PCWSTR = w!("VitalsWindow");
/// GUID_CONSOLE_DISPLAY_STATE: off, on or dimmed.
const DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
const MENU_FILL: usize = 1;
const MENU_TOP: usize = 2;
const MENU_DIM: usize = 3;
const MENU_TASKS: usize = 4;
const MENU_GLASS: usize = 5;
const MENU_QUIT: usize = 6;
/// Plus the number of the `theme::Source`.
const MENU_COLORS: usize = 10;

struct App {
    sensors: sensors::Sensors,
    ui: ui::Ui,
    /// Filling the monitor; holds the size to go back to.
    filled: bool,
    normal: RECT,
    look: Look,
    theme: theme::Theme,
    display_on: bool,
    frames: u32,
}

/// Choices from the menu, saved between runs.
#[derive(Clone, Copy, Default)]
struct Look {
    on_top: bool,
    dim: bool,
    colors: theme::Source,
    glass: bool,
}

fn main() {
    unsafe {
        if let Ok(h) = FindWindowW(CLASS, None) {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
            return;
        }
        // The CPU temperature driver only answers to administrators.
        // If the prompt is declined, carry on without CPU temperature.
        let skip = std::env::args().any(|a| a == "--no-admin");
        if !skip && sensors::cpu_temp_supported() && !IsUserAnAdmin().as_bool() && relaunch_as_admin() {
            return;
        }
        if let Err(e) = run() {
            let msg: Vec<u16> = format!("Vitals could not start.\n{e}\0").encode_utf16().collect();
            MessageBoxW(None, PCWSTR(msg.as_ptr()), NAME, MB_ICONERROR);
        }
    }
}

unsafe fn relaunch_as_admin() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let exe: Vec<u16> = exe.to_string_lossy().encode_utf16().chain([0]).collect();
    let r = ShellExecuteW(None, w!("runas"), PCWSTR(exe.as_ptr()), None, None, SW_SHOWNORMAL);
    r.0 as usize > 32
}

unsafe fn run() -> windows::core::Result<()> {
    let inst: HINSTANCE = GetModuleHandleW(None)?.into();
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wndproc),
        hInstance: inst,
        lpszClassName: CLASS,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        hIcon: LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default(),
        ..Default::default()
    };
    RegisterClassW(&wc);

    let (normal, filled, look) = load_placement();
    let hwnd = CreateWindowExW(
        if look.on_top { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) },
        CLASS,
        NAME,
        WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_SYSMENU,
        normal.left,
        normal.top,
        normal.right - normal.left,
        normal.bottom - normal.top,
        None,
        None,
        Some(inst),
        None,
    )?;
    let theme = theme::Theme::current(look.colors);
    let app = App { sensors: sensors::Sensors::new(), ui: ui::Ui::new()?, filled, normal, look, theme, display_on: true, frames: 0 };
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(app)) as isize);
    if let Some(a) = app_mut(hwnd) {
        let filled = a.filled;
        apply_fill(hwnd, filled);
    }
    apply_look(hwnd);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = RegisterPowerSettingNotification(HANDLE(hwnd.0), &DISPLAY_STATE, DEVICE_NOTIFY_WINDOW_HANDLE);
    // The slack lets Windows wake up for this together with other timers, which saves power.
    SetCoalescableTimer(Some(hwnd), 1, 1000, None, 50);

    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Ok(())
}

/// Window calls can re-enter `wndproc`, so never hold this borrow across one.
unsafe fn app_mut<'a>(hwnd: HWND) -> Option<&'a mut App> {
    (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App).as_mut()
}

unsafe fn apply_fill(hwnd: HWND, fill: bool) {
    let r = if fill {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
        mi.rcWork
    } else {
        app_mut(hwnd).map(|a| a.normal).unwrap_or_default()
    };
    if let Some(a) = app_mut(hwnd) {
        a.filled = fill;
    }
    let corner = if fill { DWMWCP_DONOTROUND } else { DWMWCP_ROUND };
    let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        (&corner as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
        4,
    );
    // No system-drawn border line.
    let none: u32 = 0xFFFF_FFFE;
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&none as *const u32).cast(), 4);
    let flags = SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, flags);
}

unsafe fn toggle_fill(hwnd: HWND) {
    let Some(filled) = app_mut(hwnd).map(|a| a.filled) else { return };
    if !filled {
        remember_normal(hwnd);
    }
    apply_fill(hwnd, !filled);
}

/// False while minimised, with the display off, or behind a window that covers it all,
/// such as a maximised app or a game.
unsafe fn can_be_seen(hwnd: HWND) -> bool {
    if IsIconic(hwnd).as_bool() || !app_mut(hwnd).is_some_and(|a| a.display_on) {
        return false;
    }
    let mut me = RECT::default();
    let _ = GetWindowRect(hwnd, &mut me);
    let mut above = GetWindow(hwnd, GW_HWNDPREV);
    while let Ok(h) = above {
        // Windows of these kinds may be see-through.
        let see_through = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP;
        if IsWindowVisible(h).as_bool() && GetWindowLongPtrW(h, GWL_EXSTYLE) as u32 & see_through.0 == 0 {
            let (mut r, mut cloaked) = (RECT::default(), 0u32);
            // Without the invisible edges that normal windows have. Fails for windows on their way out.
            let known = DwmGetWindowAttribute(h, DWMWA_EXTENDED_FRAME_BOUNDS, (&mut r as *mut RECT).cast(), 16).is_ok()
                && DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4).is_ok();
            let covers = r.left <= me.left && r.top <= me.top && r.right >= me.right && r.bottom >= me.bottom;
            if known && cloaked == 0 && covers {
                return false;
            }
        }
        above = GetWindow(h, GW_HWNDPREV);
    }
    true
}

unsafe fn toggle_dim(hwnd: HWND) {
    if let Some(a) = app_mut(hwnd) {
        a.look.dim = !a.look.dim;
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
}

/// Picks up the colours and tells Windows whether the window has see-through parts.
unsafe fn apply_look(hwnd: HWND) {
    let Some(a) = app_mut(hwnd) else { return };
    a.theme = theme::Theme::current(a.look.colors);
    // An empty blur area means plain transparency, which works whatever the
    // "Transparency effects" setting in Windows is.
    let none = CreateRectRgn(0, 0, -1, -1);
    let blur = DWM_BLURBEHIND {
        dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
        fEnable: a.look.glass.into(),
        hRgnBlur: none,
        ..Default::default()
    };
    let _ = DwmEnableBlurBehindWindow(hwnd, &blur);
    let _ = DeleteObject(none.into());
    let _ = InvalidateRect(Some(hwnd), None, false);
}

unsafe fn paint(hwnd: HWND, dc: HDC, all: bool) {
    let mut r = RECT::default();
    let _ = GetClientRect(hwnd, &mut r);
    let Some(a) = app_mut(hwnd) else { return };
    let Look { glass, dim, .. } = a.look;
    let _ = a.ui.draw(&a.sensors.stats, dc, ui::Canvas { size: (r.right, r.bottom), theme: a.theme, glass, dim }, all);
}

unsafe fn open_task_manager() {
    // The full path, since Vitals may be running as administrator.
    let root = std::env::var("SystemRoot").unwrap_or("C:\\Windows".into());
    let exe = HSTRING::from(format!("{root}\\System32\\taskmgr.exe"));
    ShellExecuteW(None, w!("open"), &exe, None, None, SW_SHOWNORMAL);
}

unsafe fn remember_normal(hwnd: HWND) {
    let mut r = RECT::default();
    let _ = GetWindowRect(hwnd, &mut r);
    if let Some(a) = app_mut(hwnd) {
        if !a.filled && !IsIconic(hwnd).as_bool() {
            a.normal = r;
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let xy = |lp: LPARAM| (lp.0 as i16 as i32, (lp.0 >> 16) as i16 as i32);
    match msg {
        // The whole window is ours to draw: no title bar or frame.
        WM_NCCALCSIZE if wp.0 != 0 => LRESULT(0),
        // Edges resize, everywhere else drags.
        WM_NCHITTEST => {
            let (x, y) = xy(lp);
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            if app_mut(hwnd).is_some_and(|a| a.filled) {
                return LRESULT(HTCAPTION as isize);
            }
            const E: i32 = 8;
            let (l, rr, t, b) = (x < r.left + E, x >= r.right - E, y < r.top + E, y >= r.bottom - E);
            let hit = match (l, rr, t, b) {
                (true, _, true, _) => HTTOPLEFT,
                (_, true, true, _) => HTTOPRIGHT,
                (true, _, _, true) => HTBOTTOMLEFT,
                (_, true, _, true) => HTBOTTOMRIGHT,
                (true, ..) => HTLEFT,
                (_, true, ..) => HTRIGHT,
                (_, _, true, _) => HTTOP,
                (_, _, _, true) => HTBOTTOM,
                _ => HTCAPTION,
            };
            LRESULT(hit as isize)
        }
        WM_NCLBUTTONDBLCLK if wp.0 as u32 == HTCAPTION => {
            toggle_fill(hwnd);
            LRESULT(0)
        }
        // Dragging a filled window would leave it stuck at monitor size.
        WM_NCLBUTTONDOWN if app_mut(hwnd).is_some_and(|a| a.filled) => {
            let _ = SetForegroundWindow(hwnd);
            LRESULT(0)
        }
        WM_NCRBUTTONUP => {
            let (x, y) = xy(lp);
            menu(hwnd, x, y);
            LRESULT(0)
        }
        WM_KEYDOWN => {
            match VIRTUAL_KEY(wp.0 as u16) {
                VK_F11 => toggle_fill(hwnd),
                VK_D => toggle_dim(hwnd),
                VK_ESCAPE if app_mut(hwnd).is_some_and(|a| a.filled) => toggle_fill(hwnd),
                _ => {}
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mm = &mut *(lp.0 as *mut MINMAXINFO);
            mm.ptMinTrackSize = POINT { x: 260, y: 260 };
            LRESULT(0)
        }
        WM_TIMER => {
            let visible = can_be_seen(hwnd);
            if let Some(a) = app_mut(hwnd) {
                a.sensors.sample(visible && a.ui.shows_apps);
                // Checked here because Windows doesn't tell programs running as administrator.
                if a.theme != theme::Theme::current(a.look.colors) {
                    apply_look(hwnd);
                }
            }
            if visible {
                let dc = GetDC(Some(hwnd));
                // Once a minute everything, in case something else drew over the window.
                let all = app_mut(hwnd).is_some_and(|a| {
                    a.frames = (a.frames + 1) % 60;
                    a.frames == 0
                });
                paint(hwnd, dc, all);
                ReleaseDC(Some(hwnd), dc);
            }
            LRESULT(0)
        }
        WM_SIZE => {
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        // The taskbar or a monitor changed: fill the new area.
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            if app_mut(hwnd).is_some_and(|a| a.filled) {
                apply_fill(hwnd, true);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_POWERBROADCAST if wp.0 as u32 == PBT_POWERSETTINGCHANGE && lp.0 != 0 => {
            let s = &*(lp.0 as *const POWERBROADCAST_SETTING);
            if let Some(a) = app_mut(hwnd).filter(|_| s.PowerSetting == DISPLAY_STATE) {
                a.display_on = s.Data[0] != 0;
            }
            LRESULT(1)
        }
        // Windows would paint its own border over the edges, here and when the focus changes.
        WM_NCPAINT => LRESULT(0),
        WM_NCACTIVATE => DefWindowProcW(hwnd, msg, wp, LPARAM(-1)),
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            paint(hwnd, dc, true);
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ENDSESSION if wp.0 != 0 => {
            save_placement(hwnd);
            LRESULT(0)
        }
        WM_DESTROY => {
            save_placement(hwnd);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe fn menu(hwnd: HWND, x: i32, y: i32) {
    let Some((filled, look)) = app_mut(hwnd).map(|a| (a.filled, a.look)) else { return };
    let Ok(m) = CreatePopupMenu() else { return };
    let check = |on| if on { MF_CHECKED } else { MF_UNCHECKED };
    let _ = AppendMenuW(m, MF_GRAYED, 0, NAME);
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(m, check(filled), MENU_FILL, w!("Fill this screen\tF11"));
    let _ = AppendMenuW(m, check(look.on_top), MENU_TOP, w!("Always on top"));
    let _ = AppendMenuW(m, check(look.dim), MENU_DIM, w!("Dim\tD"));
    // Destroyed along with the menu it is in.
    if let Ok(colors) = CreatePopupMenu() {
        let names = [w!("Vitals dark"), w!("Windows theme"), w!("Full Windows color")];
        for (i, name) in names.into_iter().enumerate() {
            let _ = AppendMenuW(colors, MF_STRING, MENU_COLORS + i, name);
        }
        let first = MENU_COLORS as u32;
        let _ = CheckMenuRadioItem(colors, first, first + 2, first + look.colors as u32, MF_BYCOMMAND.0);
        let _ = AppendMenuW(m, MF_POPUP, colors.0 as usize, w!("Colors"));
    }
    let _ = AppendMenuW(m, check(look.glass), MENU_GLASS, w!("Transparent"));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(m, MF_STRING, MENU_TASKS, w!("Open Task Manager"));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(m, MF_STRING, MENU_QUIT, w!("Quit"));
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, x, y, None, hwnd, None);
    let _ = DestroyMenu(m);
    match cmd.0 as usize {
        MENU_FILL => toggle_fill(hwnd),
        MENU_TOP => {
            if let Some(a) = app_mut(hwnd) {
                a.look.on_top = !look.on_top;
            }
            let z = if look.on_top { HWND_NOTOPMOST } else { HWND_TOPMOST };
            let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        MENU_DIM => toggle_dim(hwnd),
        MENU_GLASS => {
            if let Some(a) = app_mut(hwnd) {
                a.look.glass = !look.glass;
            }
            apply_look(hwnd);
        }
        n if n >= MENU_COLORS => {
            if let Some(a) = app_mut(hwnd) {
                a.look.colors = theme::Source::from_number((n - MENU_COLORS) as i32);
            }
            apply_look(hwnd);
        }
        MENU_TASKS => open_task_manager(),
        MENU_QUIT => {
            let _ = DestroyWindow(hwnd);
        }
        _ => {}
    }
}

// ------------------------------------------------ remembered window position

fn settings_path() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("vitals.ini"))
}

unsafe fn save_placement(hwnd: HWND) {
    remember_normal(hwnd);
    if let (Some(a), Some(p)) = (app_mut(hwnd), settings_path()) {
        let r = a.normal;
        let l = a.look;
        let flags = [a.filled as i32, l.on_top as i32, l.dim as i32, l.colors as i32, l.glass as i32];
        let v = [&[r.left, r.top, r.right, r.bottom], &flags[..]].concat();
        let _ = std::fs::write(p, v.iter().map(i32::to_string).collect::<Vec<_>>().join(" "));
    }
}

/// Last position, or filling the smallest monitor on first run.
unsafe fn load_placement() -> (RECT, bool, Look) {
    if let Some(s) = settings_path().and_then(|p| std::fs::read_to_string(p).ok()) {
        let v: Vec<i32> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        // Files from older versions have fewer settings.
        if let [left, top, right, bottom, ref flags @ ..] = v[..] {
            let r = RECT { left, top, right, bottom };
            if right - left >= 200 && bottom - top >= 200 && !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() {
                let on = |i: usize| flags.get(i).is_some_and(|&f| f != 0);
                let colors = theme::Source::from_number(flags.get(3).copied().unwrap_or(0));
                return (r, on(0), Look { on_top: on(1), dim: on(2), colors, glass: on(4) });
            }
        }
    }
    unsafe extern "system" fn each(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> windows::core::BOOL {
        let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut mi);
        (*(out.0 as *mut Vec<MONITORINFO>)).push(mi);
        true.into()
    }
    let mut all: Vec<MONITORINFO> = Vec::new();
    let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut all as *mut _ as isize));
    // The smallest screen is most likely the side monitor, whichever one is set as primary.
    let pixels = |m: &&MONITORINFO| (m.rcMonitor.right - m.rcMonitor.left) * (m.rcMonitor.bottom - m.rcMonitor.top);
    let area = all.iter().min_by_key(pixels).map_or(RECT { left: 0, top: 0, right: 900, bottom: 1000 }, |m| m.rcWork);
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    let (nw, nh) = ((w * 3 / 4).min(560), (h * 3 / 4).min(980));
    let (left, top) = (area.left + (w - nw) / 2, area.top + (h - nh) / 2);
    (RECT { left, top, right: left + nw, bottom: top + nh }, all.len() > 1, Look::default())
}
