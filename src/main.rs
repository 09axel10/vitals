#![windows_subsystem = "windows"]
mod any_gpu;
mod sensors;
mod ui;

use std::path::PathBuf;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const NAME: PCWSTR = w!("Vitals by Bori3Design");
const CLASS: PCWSTR = w!("VitalsWindow");
const MENU_FILL: usize = 1;
const MENU_TOP: usize = 2;
const MENU_DIM: usize = 3;
const MENU_TASKS: usize = 4;
const MENU_QUIT: usize = 5;

struct App {
    sensors: sensors::Sensors,
    ui: ui::Ui,
    /// Filling the monitor; holds the size to go back to.
    filled: bool,
    normal: RECT,
    on_top: bool,
    dim: bool,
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

    let (normal, filled, on_top, dim) = load_placement();
    let hwnd = CreateWindowExW(
        if on_top { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) },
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
    let app = App { sensors: sensors::Sensors::new(), ui: ui::Ui::new()?, filled, normal, on_top, dim };
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(app)) as isize);
    if let Some(a) = app_mut(hwnd) {
        let filled = a.filled;
        apply_fill(hwnd, filled);
    }
    let _ = ShowWindow(hwnd, SW_SHOW);
    SetTimer(Some(hwnd), 1, 1000, None);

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

unsafe fn toggle_dim(hwnd: HWND) {
    if let Some(a) = app_mut(hwnd) {
        a.dim = !a.dim;
    }
    let _ = InvalidateRect(Some(hwnd), None, false);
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
            if let Some(a) = app_mut(hwnd) {
                a.sensors.sample();
            }
            if !IsIconic(hwnd).as_bool() {
                let _ = InvalidateRect(Some(hwnd), None, false);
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
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            if let Some(a) = app_mut(hwnd) {
                let _ = a.ui.draw(&a.sensors.stats, dc, r.right, r.bottom, a.dim);
            }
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
    let Some((filled, on_top, dim)) = app_mut(hwnd).map(|a| (a.filled, a.on_top, a.dim)) else { return };
    let Ok(m) = CreatePopupMenu() else { return };
    let check = |on| if on { MF_CHECKED } else { MF_UNCHECKED };
    let _ = AppendMenuW(m, MF_GRAYED, 0, NAME);
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    let _ = AppendMenuW(m, check(filled), MENU_FILL, w!("Fill this screen\tF11"));
    let _ = AppendMenuW(m, check(on_top), MENU_TOP, w!("Always on top"));
    let _ = AppendMenuW(m, check(dim), MENU_DIM, w!("Dim\tD"));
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
                a.on_top = !on_top;
            }
            let z = if on_top { HWND_NOTOPMOST } else { HWND_TOPMOST };
            let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
        MENU_DIM => toggle_dim(hwnd),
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
        let (f, t, d) = (a.filled as i32, a.on_top as i32, a.dim as i32);
        let _ = std::fs::write(p, format!("{} {} {} {} {f} {t} {d}", r.left, r.top, r.right, r.bottom));
    }
}

/// Last position, or filling the smallest monitor on first run.
unsafe fn load_placement() -> (RECT, bool, bool, bool) {
    if let Some(s) = settings_path().and_then(|p| std::fs::read_to_string(p).ok()) {
        let v: Vec<i32> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        // Files from before 0.2 have no dim setting.
        if let [left, top, right, bottom, f, t, ref rest @ ..] = v[..] {
            let r = RECT { left, top, right, bottom };
            if right - left >= 200 && bottom - top >= 200 && !MonitorFromRect(&r, MONITOR_DEFAULTTONULL).is_invalid() {
                return (r, f != 0, t != 0, rest.first().is_some_and(|&d| d != 0));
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
    (RECT { left, top, right: left + nw, bottom: top + nh }, all.len() > 1, false, false)
}
