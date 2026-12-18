#![windows_subsystem = "windows"]

use lotuspulse_core::{
    Result,
    cpu_temp::{Sample, SampleDirectory},
    ryzen::{RyzenTemperature, Stage, StageEvent},
    wide,
};
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    mem::zeroed,
    path::PathBuf,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU32, Ordering},
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, INVALID_HANDLE_VALUE,
        LPARAM, LRESULT, WPARAM,
    },
    System::{
        Console::{
            ATTACH_PARENT_PROCESS, AttachConsole, CTRL_BREAK_EVENT, CTRL_C_EVENT, GetStdHandle,
            STD_OUTPUT_HANDLE, SetConsoleCtrlHandler,
        },
        LibraryLoader::GetModuleHandleW,
        Threading::{CreateMutexW, GetCurrentThreadId},
    },
    UI::{Shell::IsUserAnAdmin, WindowsAndMessaging::*},
};

struct Handle(HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

static MESSAGE_THREAD: AtomicU32 = AtomicU32::new(0);
const TIMER: usize = 1;
const INTERVAL_MS: u32 = 2_000;

unsafe extern "system" fn console_control(kind: u32) -> i32 {
    if matches!(kind, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
        unsafe { PostThreadMessageW(MESSAGE_THREAD.load(Ordering::Relaxed), WM_QUIT, 0, 0) }
    } else {
        0
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION if w != 0 => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, message, w, l) },
    }
}

fn acquire_instance() -> io::Result<Option<Handle>> {
    let name = wide("Global\\LotusPulse.CpuTemperature");
    let instance = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    if instance.is_null() {
        return Err(io::Error::last_os_error());
    }
    let already_running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    Ok((!already_running).then_some(Handle(instance)))
}

fn run() -> Result<()> {
    let Some(_singleton) = acquire_instance()? else {
        return Ok(());
    };

    let data = SampleDirectory::create()?;
    let class_name = wide("LotusPulseCpuTemperature");
    // A hidden top-level window receives logoff and shutdown messages.
    let hwnd = unsafe {
        let module = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            lpszClassName: class_name.as_ptr(),
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        MESSAGE_THREAD.store(GetCurrentThreadId(), Ordering::Relaxed);
        if AttachConsole(ATTACH_PARENT_PROCESS) != 0 {
            SetConsoleCtrlHandler(Some(console_control), 1);
        }
        hwnd
    };

    let mut sdk = RyzenTemperature::default();
    let result = (|| {
        let mut read_and_schedule = || -> Result<()> {
            // A reader holding the sample file can make one replace fail; skip that tick, as
            // Task Scheduler does not restart a helper that exits with an error.
            let _ = data.publish(&Sample::new(sdk.sample()));
            if unsafe { SetTimer(hwnd, TIMER, INTERVAL_MS, None) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            Ok(())
        };
        read_and_schedule()?;
        let mut message: MSG = unsafe { zeroed() };
        loop {
            match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
                -1 => return Err(io::Error::last_os_error().into()),
                0 => return Ok(()),
                _ if message.message == WM_TIMER
                    && message.hwnd == hwnd
                    && message.wParam == TIMER =>
                {
                    unsafe { KillTimer(hwnd, TIMER) };
                    read_and_schedule()?;
                }
                _ => {
                    unsafe { DispatchMessageW(&message) };
                }
            }
        }
    })();
    unsafe {
        SetConsoleCtrlHandler(Some(console_control), 0);
        DestroyWindow(hwnd);
    }
    result
}

struct ProbeLog {
    fallback: File,
    fallback_path: PathBuf,
    shared: Option<File>,
    fallback_error: Option<io::Error>,
}

impl ProbeLog {
    fn new() -> Result<Self> {
        let stdout = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if stdout.is_null() || stdout == INVALID_HANDLE_VALUE {
            unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
        }
        let (fallback, fallback_path) = tempfile::Builder::new()
            .prefix("LotusPulse-probe-")
            .suffix(".txt")
            .tempfile()?
            .keep()?;
        let mut log = Self {
            fallback,
            fallback_path,
            shared: None,
            fallback_error: None,
        };
        let fallback = log.fallback_path.clone();
        log.line(format_args!(
            "LotusPulse CPU temperature probe. Fallback log: {}",
            fallback.display()
        ));
        Ok(log)
    }

    fn line(&mut self, message: std::fmt::Arguments<'_>) {
        let line = format!("{message}\n");
        let mut stdout = io::stdout().lock();
        let _ = stdout
            .write_all(line.as_bytes())
            .and_then(|()| stdout.flush());
        if let Err(error) = self.fallback.write_all(line.as_bytes()) {
            self.fallback_error = Some(error);
        }
        if let Some(shared) = &mut self.shared
            && shared.write_all(line.as_bytes()).is_err()
        {
            self.shared = None;
        }
    }

    fn use_shared_directory(&mut self, data: &SampleDirectory) -> io::Result<()> {
        let mut shared = data.create_probe_log()?;
        shared.write_all(&fs::read(&self.fallback_path)?)?;
        self.shared = Some(shared);
        Ok(())
    }

    fn observe(&mut self, stage: Stage, event: StageEvent) {
        let label = stage.label();
        match event {
            StageEvent::Begin => self.line(format_args!("{label}: begin")),
            StageEvent::Success => self.line(format_args!("{label}: ok")),
            StageEvent::Failed(error) => self.line(format_args!("{label}: {error}")),
            StageEvent::Skipped => {
                self.line(format_args!("{label}: skipped (prerequisite unavailable)"))
            }
        }
    }

    fn finish(self) -> io::Result<()> {
        drop(self.fallback);
        if self.shared.is_some() {
            fs::remove_file(self.fallback_path)?;
        } else if let Some(error) = self.fallback_error {
            return Err(error);
        }
        Ok(())
    }
}

fn probe() -> Result<()> {
    let mut log = ProbeLog::new()?;
    if let Err(error) = require_admin() {
        log.line(format_args!("elevation: {error}"));
        return Err(error);
    }
    let Some(_singleton) = acquire_instance()? else {
        log.line(format_args!(
            "singleton: CPU temperature helper is already running"
        ));
        return Err("CPU temperature helper is already running".into());
    };

    log.line(format_args!("directory create and validate: begin"));
    let data = SampleDirectory::create();
    match &data {
        Ok(data) => {
            log.line(format_args!("directory create and validate: ok"));
            if let Err(error) = log.use_shared_directory(data) {
                log.line(format_args!("ProgramData probe log unavailable: {error}"));
            }
        }
        Err(error) => log.line(format_args!("directory create and validate: {error}")),
    }

    let mut sdk = RyzenTemperature::default();
    let result = sdk.sample_with(|stage, event| log.observe(stage, event));
    if let Ok(metrics) = &result {
        log.line(format_args!(
            "temperature: {:.2} C ({:?}), PPT: {:.2} W, peak clock: {:.2} MHz",
            metrics.temperature, metrics.source, metrics.package_power, metrics.peak_clock
        ));
    }
    let cleanup = sdk.close_with(|stage, event| log.observe(stage, event));
    let result = result.and_then(|metrics| cleanup.map(|()| metrics));
    let sdk_error = result.as_ref().err().map(ToString::to_string);
    log.line(format_args!("publish: begin"));
    let published = data.and_then(|data| data.publish(&Sample::new(result)));
    match &published {
        Ok(()) => log.line(format_args!("publish: ok")),
        Err(error) => log.line(format_args!("publish: {error}")),
    }
    log.finish()?;
    published?;
    sdk_error.map_or(Ok(()), |error| Err(error.into()))
}

fn require_admin() -> Result<()> {
    if unsafe { IsUserAnAdmin() } == 0 {
        return Err("AMD SDK requires elevation".into());
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    match args.next() {
        None => require_admin().and_then(|()| run()),
        Some(arg) if arg == "--probe" && args.next().is_none() => probe(),
        Some(arg) if arg == "--remove-data" && args.next().is_none() => {
            require_admin().and_then(|()| SampleDirectory::remove())
        }
        _ => Err("usage: lotuspulse-cputemp [--probe | --remove-data]".into()),
    }
}
