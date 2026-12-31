//! One-file installer for Vitals by Bori3Design. Also acts as the uninstaller (`--uninstall`).
//! `--silent` shows no dialogs and leaves the optional driver alone.
#![windows_subsystem = "windows"]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{env, fs, thread};
use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::RemoteDesktop::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Built first by build-installer.ps1.
const APP: &[u8] = include_bytes!(env!("VITALS_EXE"));
const NAME: &str = "Vitals by Bori3Design";
const PAWNIO_DLL: &str = "C:\\Program Files\\PawnIO\\PawnIOLib.dll";
const UNINSTALL_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Vitals");
const NO_WINDOW: u32 = 0x0800_0000;

type Result<T> = std::result::Result<T, String>;

fn main() {
    let has = |flag: &str| env::args().any(|a| a == flag);
    let silent = has("--silent");
    let result = if has("--uninstall") { uninstall(silent) } else { install(silent) };
    if let Err(e) = result {
        if !silent {
            say(&format!("Something went wrong.\n\n{e}"), MB_ICONERROR);
        }
        std::process::exit(1);
    }
}

fn say(text: &str, style: MESSAGEBOX_STYLE) -> bool {
    let r = unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Vitals by Bori3Design Setup"), style | MB_SETFOREGROUND) };
    r == IDYES || r == IDOK
}

fn folder(var: &str, fallback: &str) -> PathBuf {
    env::var_os(var).map_or_else(|| fallback.into(), PathBuf::from)
}
fn app_dir() -> PathBuf {
    folder("ProgramFiles", "C:\\Program Files").join("Vitals")
}
fn shortcut(name: &str) -> PathBuf {
    let menu = folder("ProgramData", "C:\\ProgramData").join("Microsoft\\Windows\\Start Menu\\Programs");
    menu.join(format!("{name}.lnk"))
}
fn system32(exe: &str) -> PathBuf {
    folder("SystemRoot", "C:\\Windows").join("System32").join(exe)
}

fn install(silent: bool) -> Result<()> {
    let intro = "Install Vitals by Bori3Design on this PC?\n\n\
        It goes in Program Files and starts when you sign in. \
        You can remove it any time in Settings > Apps.";
    if !silent && !say(intro, MB_YESNO | MB_ICONQUESTION) {
        return Ok(());
    }
    let mut note = "";
    if !silent && cpu_supported() && !Path::new(PAWNIO_DLL).exists() {
        let ask = "Show CPU temperature and power too?\n\n\
            Windows needs a driver for that. Choosing Yes downloads and installs PawnIO \
            (pawnio.eu) with winget and accepts its licence. It gives programs running as \
            administrator low-level hardware access.\n\nEverything else works without it.";
        if say(ask, MB_YESNO | MB_ICONQUESTION) && !install_pawnio() {
            note = "\n\nThe PawnIO driver could not be installed, so CPU temperature won't show. \
                You can install it yourself from pawnio.eu.";
        }
    }

    close_app()?;
    let dir = app_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    write(&dir.join("Vitals.exe"), APP)?;
    let me = env::current_exe().and_then(fs::read).map_err(|e| e.to_string())?;
    write(&dir.join("Uninstall.exe"), &me)?;
    create_task(&dir)?;
    create_shortcut(&dir).map_err(|e| format!("Could not create the Start menu entry: {e}"))?;
    // Its name before 0.2.
    let _ = fs::remove_file(shortcut("Vitals"));
    register_uninstaller(&dir)?;
    schtasks(&["/run", "/tn", "Vitals"])?;
    if !silent {
        say(&format!("{NAME} is installed and running.{note}"), MB_ICONINFORMATION);
    }
    Ok(())
}

fn uninstall(silent: bool) -> Result<()> {
    if !silent && !say("Remove Vitals by Bori3Design from this PC?", MB_YESNO | MB_ICONQUESTION) {
        return Ok(());
    }
    close_app()?;
    let _ = schtasks(&["/delete", "/tn", "Vitals", "/f"]);
    let _ = fs::remove_file(shortcut(NAME));
    let dir = app_dir();
    for f in ["Vitals.exe", "vitals.ini"] {
        let _ = fs::remove_file(dir.join(f));
    }
    unsafe {
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, UNINSTALL_KEY);
    }
    if !silent {
        let pawn = if Path::new(PAWNIO_DLL).exists() {
            "\n\nThe PawnIO driver is still installed, because other programs may use it. \
             You can remove it in Settings > Apps."
        } else {
            ""
        };
        say(&format!("{NAME} was removed.{pawn}"), MB_ICONINFORMATION);
    }
    // A running program can't delete itself, so a helper does it a moment later.
    // `rmdir` without /s only removes the folder if nothing else is in it.
    let tail = format!("/c ping -n 3 127.0.0.1 >nul & del \"{0}\\Uninstall.exe\" & rmdir \"{0}\"", dir.display());
    let _ = Command::new(system32("cmd.exe"))
        .raw_arg(tail)
        .current_dir(folder("SystemRoot", "C:\\Windows"))
        .creation_flags(NO_WINDOW)
        .spawn();
    Ok(())
}

/// Asks a running copy to close, so it saves its window position.
fn close_app() -> Result<()> {
    for _ in 0..50 {
        unsafe {
            let Ok(h) = FindWindowW(w!("VitalsWindow"), None) else { return Ok(()) };
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        thread::sleep(Duration::from_millis(200));
    }
    Err("Vitals is still running. Close it and try again.".into())
}

fn write(path: &Path, data: &[u8]) -> Result<()> {
    let mut last = String::new();
    // The old exe stays locked for a moment after its window closes.
    for _ in 0..25 {
        match fs::write(path, data) {
            Ok(()) => return Ok(()),
            Err(e) => last = e.to_string(),
        }
        thread::sleep(Duration::from_millis(200));
    }
    Err(format!("Could not write {}: {last}", path.display()))
}

fn schtasks(args: &[&str]) -> Result<()> {
    let out = Command::new(system32("schtasks.exe"))
        .args(args)
        .creation_flags(NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("Task Scheduler said: {}", String::from_utf8_lossy(&out.stderr).trim()))
    }
}

/// The person signed in here, even if someone else's admin account approved the prompt.
fn session_user() -> Result<String> {
    let query = |class| unsafe {
        let (mut p, mut n) = (PWSTR::null(), 0u32);
        WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, class, &mut p, &mut n).ok()?;
        let s = p.to_string().ok();
        WTSFreeMemory(p.0.cast());
        s.filter(|s| !s.is_empty())
    };
    match (query(WTSDomainName), query(WTSUserName)) {
        (Some(d), Some(u)) => Ok(format!("{d}\\{u}")),
        _ => Err("Could not tell who is signed in.".into()),
    }
}

/// Starts at sign-in with admin rights and no prompt. No time limit: the default
/// would close the app after three days.
fn create_task(dir: &Path) -> Result<()> {
    let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let user = esc(&session_user()?);
    let exe = esc(&dir.join("Vitals.exe").to_string_lossy());
    let xml = format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
<Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType>
<RunLevel>HighestAvailable</RunLevel></Principal></Principals>
<Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
<ExecutionTimeLimit>PT0S</ExecutionTimeLimit><Priority>5</Priority></Settings>
<Actions Context="Author"><Exec><Command>{exe}</Command></Exec></Actions>
</Task>"#
    );
    let bytes: Vec<u8> = [0xFEFFu16].into_iter().chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
    let file = dir.join("task.xml");
    write(&file, &bytes)?;
    let r = schtasks(&["/create", "/tn", "Vitals", "/xml", &file.to_string_lossy(), "/f"]);
    let _ = fs::remove_file(file);
    r
}

/// The Start menu entry goes through the task, so it never prompts either.
fn create_shortcut(dir: &Path) -> windows::core::Result<()> {
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.SetPath(&HSTRING::from(system32("schtasks.exe").as_path()))?;
        link.SetArguments(w!("/run /tn Vitals"))?;
        link.SetIconLocation(&HSTRING::from(dir.join("Vitals.exe").as_path()), 0)?;
        link.SetShowCmd(SW_SHOWMINNOACTIVE)?;
        link.cast::<IPersistFile>()?.Save(&HSTRING::from(shortcut(NAME).as_path()), true)
    }
}

fn register_uninstaller(dir: &Path) -> Result<()> {
    let text = |name: PCWSTR, value: &str| unsafe {
        let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
        let len = (v.len() * 2) as u32;
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, UNINSTALL_KEY, name, REG_SZ.0, Some(v.as_ptr().cast()), len)
    };
    let number = |name: PCWSTR, value: u32| unsafe {
        RegSetKeyValueW(HKEY_LOCAL_MACHINE, UNINSTALL_KEY, name, REG_DWORD.0, Some((&value as *const u32).cast()), 4)
    };
    let un = dir.join("Uninstall.exe");
    for r in [
        text(w!("DisplayName"), NAME),
        text(w!("Publisher"), "Bori3Design"),
        text(w!("DisplayVersion"), env!("CARGO_PKG_VERSION")),
        text(w!("DisplayIcon"), &dir.join("Vitals.exe").to_string_lossy()),
        text(w!("InstallLocation"), &dir.to_string_lossy()),
        text(w!("UninstallString"), &format!("\"{}\" --uninstall", un.display())),
        text(w!("QuietUninstallString"), &format!("\"{}\" --uninstall --silent", un.display())),
        number(w!("NoModify"), 1),
        number(w!("NoRepair"), 1),
        number(w!("EstimatedSize"), (APP.len() * 2 / 1024) as u32),
    ] {
        if r.0 != 0 {
            return Err(format!("Could not register the uninstaller (error {}).", r.0));
        }
    }
    Ok(())
}

fn cpu_supported() -> bool {
    env::var("PROCESSOR_IDENTIFIER").is_ok_and(|v| v.contains("AuthenticAMD") || v.contains("GenuineIntel"))
}

fn install_pawnio() -> bool {
    let ok = Command::new("winget")
        .args(["install", "--id", "namazso.PawnIO", "-e", "--source", "winget", "--silent"])
        .args(["--disable-interactivity", "--accept-source-agreements", "--accept-package-agreements"])
        .creation_flags(NO_WINDOW)
        .status()
        .is_ok_and(|s| s.success());
    ok && Path::new(PAWNIO_DLL).exists()
}
