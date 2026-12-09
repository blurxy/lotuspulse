use lotuspulse_core::{Result, data_directory_from, wide};
use std::{
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    ptr::null_mut,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, WAIT_OBJECT_0},
    System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    },
    UI::WindowsAndMessaging::*,
};

pub const APP_ID: &str = "blurxy.LotusPulse";
const LEGACY_CLASS: &str = "LotusPulse.Panel";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Show,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handoff {
    AlreadyRunning = 1,
    Show = 2,
    Quit = 3,
}

impl Handoff {
    pub fn parse(command: usize, reserved: isize) -> Option<Self> {
        match (command, reserved) {
            (1, 0) => Some(Self::AlreadyRunning),
            (2, 0) => Some(Self::Show),
            (3, 0) => Some(Self::Quit),
            _ => None,
        }
    }
}

pub fn options() -> Result<(Action, PathBuf)> {
    let (action, data_args) = parse(std::env::args_os().skip(1))?;
    Ok((action, data_directory_from(data_args.into_iter())?))
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<(Action, Vec<OsString>)> {
    let mut action = Action::Open;
    let mut data = Vec::new();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        if arg == "--data-directory" && data.is_empty() {
            data.push(arg);
            data.push(args.next().ok_or("expected a data directory")?);
        } else if action == Action::Open && arg == "--show" {
            action = Action::Show;
        } else if action == Action::Open && arg == "--quit" {
            action = Action::Quit;
        } else {
            return Err("usage: [--show | --quit] [--data-directory PATH]".into());
        }
    }
    Ok((action, data))
}

pub fn message() -> u32 {
    unsafe { RegisterWindowMessageW(wide("blurxy.LotusPulse.Handoff").as_ptr()) }
}

struct Process(HANDLE);

impl Process {
    fn open(pid: u32) -> Result<Self> {
        let handle = unsafe {
            OpenProcess(
                PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                pid,
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self(handle))
    }

    fn is_legacy(&self) -> bool {
        let Some(home) = std::env::var_os("USERPROFILE") else {
            return false;
        };
        let expected = PathBuf::from(home)
            .join(".local")
            .join("bin")
            .join("lotuspulse.exe");
        let mut image = vec![0; 32768];
        let mut len = image.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(self.0, 0, image.as_mut_ptr(), &mut len) };
        ok != 0
            && String::from_utf16_lossy(&image[..len as usize])
                .eq_ignore_ascii_case(&expected.to_string_lossy())
    }

    fn wait(&self) -> Result<()> {
        if unsafe { WaitForSingleObject(self.0, 15_000) } == WAIT_OBJECT_0 {
            Ok(())
        } else {
            Err("LotusPulse did not exit cleanly within 15 seconds".into())
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

fn pid(window: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut pid) };
    pid
}

pub fn send(class: &str, message: u32, command: Handoff) -> Result<()> {
    let class = wide(class);
    let start = Instant::now();
    loop {
        let hwnd = unsafe { FindWindowW(class.as_ptr(), null_mut()) };
        if !hwnd.is_null() {
            let pid = pid(hwnd);
            let process = if command == Handoff::Quit {
                Some(Process::open(pid)?)
            } else {
                unsafe { AllowSetForegroundWindow(pid) };
                None
            };
            if unsafe { PostMessageW(hwnd, message, command as usize, 0) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            return process.map_or(Ok(()), |process| process.wait());
        }
        if start.elapsed() >= Duration::from_secs(5) {
            return Err("The running LotusPulse panel did not become available".into());
        }
        thread::sleep(Duration::from_millis(25));
    }
}

pub fn quit_legacy(data: &Path) -> Result<()> {
    let Some(local) = std::env::var_os("LOCALAPPDATA") else {
        return Ok(());
    };
    if !PathBuf::from(local)
        .join("LotusPulse")
        .canonicalize()
        .is_ok_and(|p| p == data)
    {
        return Ok(());
    }
    let hwnd = unsafe { FindWindowW(wide(LEGACY_CLASS).as_ptr(), null_mut()) };
    if hwnd.is_null() {
        return Ok(());
    }
    let process = Process::open(pid(hwnd))?;
    if !process.is_legacy() {
        return Ok(());
    }
    // Releases before the handoff protocol used menu command 2 for an orderly quit.
    if unsafe { PostMessageW(hwnd, WM_COMMAND, 2, 0) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    process.wait()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_known_handoff_messages() {
        assert_eq!(Handoff::parse(1, 0), Some(Handoff::AlreadyRunning));
        assert_eq!(Handoff::parse(2, 0), Some(Handoff::Show));
        assert_eq!(Handoff::parse(3, 0), Some(Handoff::Quit));
        assert_eq!(Handoff::parse(4, 0), None);
        assert_eq!(Handoff::parse(1, 1), None);
    }

    #[test]
    fn accepts_show_and_an_isolated_directory_in_either_order() {
        let args = ["--data-directory", "sample data", "--show"].map(OsString::from);
        let (action, data) = parse(args).unwrap();
        assert_eq!(action, Action::Show);
        assert_eq!(data, ["--data-directory", "sample data"]);
        assert!(parse(["--show", "--quit"].map(OsString::from)).is_err());
        assert!(parse(["--data-directory"].map(OsString::from)).is_err());
    }
}
