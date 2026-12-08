#![windows_subsystem = "windows"]

mod dashboard;
mod preferences;

use dashboard::{Palette, Renderer};
use lotuspulse_core::monitor::{Monitor, Snapshot};
use lotuspulse_core::{
    Config, Theme,
    history::{self, Cause, Event},
};
use lotuspulse_core::{Result, data_directory, wide};
use std::path::PathBuf;
use std::{
    cell::RefCell,
    fmt::Write,
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::Win32::Graphics::{
    Dwm::DwmSetWindowAttribute,
    Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::{
        CreateFontW, DC_BRUSH, DeleteObject, GetStockObject, HDC, HFONT, SetBkColor,
        SetDCBrushColor, SetTextColor, UpdateWindow,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{EM_GETFIRSTVISIBLELINE, EM_LINESCROLL, EM_SETMARGINS},
        HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
            SetProcessDpiAwarenessContext,
        },
        Shell::{
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE,
            NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};

const SAMPLE: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const OPEN: u32 = 1;
const EXIT: u32 = 2;

struct Ui {
    monitor: Monitor,
    renderer: Renderer,
    palette: Palette,
    data: PathBuf,
    config: Config,
    details: bool,
    detail_text: DetailText,
    replay: Option<Event>,
    readout: HWND,
    font: HFONT,
    snapshot: Snapshot,
    icon: HICON,
    status: Option<TrayState>,
    restore_message: u32,
    last_disk_alert: Option<u64>,
    first_sample: bool,
}

thread_local! {
    static STATE: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq)]
enum TrayState {
    Ready,
    Busy,
    Hot,
    Pressure,
    Warning,
    Unknown,
}

impl TrayState {
    fn label(self) -> &'static str {
        match self {
            Self::Busy => "Busy",
            Self::Hot => "GPU heat",
            Self::Ready => "Headroom available",
            Self::Pressure => "Resource pressure",
            Self::Warning => "Low disk space",
            Self::Unknown => "Readings unavailable",
        }
    }

    fn rgb(self) -> (u8, u8, u8) {
        match self {
            Self::Busy => (62, 119, 184),
            Self::Hot => (188, 62, 52),
            Self::Ready => (38, 160, 137),
            Self::Pressure => (199, 101, 32),
            Self::Warning => (178, 62, 60),
            Self::Unknown => (92, 110, 129),
        }
    }
}

fn main() {
    if let Err(error) = unsafe { run() } {
        eprintln!("LotusPulse: {error}");
        std::process::exit(1);
    }
}

unsafe fn run() -> Result<()> {
    let data = data_directory()?;
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class = wide("LotusPulse.Panel");
        let registered = RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            lpszClassName: class.as_ptr(),
            ..WNDCLASSW::default()
        });
        if registered == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            wide("LotusPulse").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            570,
            666,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let readout = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            null(),
            WS_CHILD
                | WS_VSCROLL
                | WS_TABSTOP
                | ES_MULTILINE as u32
                | ES_READONLY as u32
                | ES_AUTOVSCROLL as u32,
            1,
            1,
            1,
            1,
            hwnd,
            null_mut(),
            instance,
            null(),
        );
        if readout.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        let font = CreateFontW(
            -15 * dpi / 96,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            wide("Segoe UI").as_ptr(),
        );
        SendMessageW(readout, WM_SETFONT, font as usize, 0);
        let margin = (16 * dpi / 96) as isize;
        SendMessageW(readout, EM_SETMARGINS, 3, margin | margin << 16);

        let window = hwnd as usize;
        let config = Config::read(&data)?;
        let dark = preferences::dark(config.theme);
        title_theme(hwnd, dark);
        let monitor = Monitor::start(data.clone(), move || {
            PostMessageW(window as HWND, SAMPLE, 0, 0);
        })?;
        let restore_message = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let icon = indicator(TrayState::Unknown);
        STATE.with(|state| {
            *state.borrow_mut() = Some(Ui {
                monitor,
                data,
                config,
                palette: Palette::new(dark),
                renderer: Renderer::new(dpi),
                details: false,
                detail_text: DetailText::default(),
                replay: None,
                snapshot: Snapshot::default(),
                readout,
                font,
                icon,
                status: None,
                restore_message,
                last_disk_alert: None,
                first_sample: true,
            })
        });
        if !tray_icon(hwnd, icon, "Starting", NIM_ADD) {
            DestroyWindow(hwnd);
            return Err("Windows notification area did not accept the tray icon".into());
        }
        layout(hwnd, readout);

        let mut msg = MSG::default();
        loop {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                0 => break,
                -1 => return Err(std::io::Error::last_os_error().into()),
                _ => {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        Ok(())
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match message {
            SAMPLE => refresh(hwnd),
            TRAY if l as u32 == WM_LBUTTONUP => open_panel(hwnd),
            TRAY if l as u32 == WM_RBUTTONUP => popup(hwnd),
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                paint(hwnd, dc);
                EndPaint(hwnd, &ps);
            }
            WM_PRINTCLIENT => paint(hwnd, w as HDC),
            WM_SETTINGCHANGE | WM_THEMECHANGED => apply_theme(hwnd),
            WM_SHOWWINDOW => {
                STATE.with(|s| {
                    if let Some(ui) = s.borrow().as_ref() {
                        ui.monitor.panel(w != 0);
                    }
                });
                return DefWindowProcW(hwnd, message, w, l);
            }
            WM_GETMINMAXINFO => {
                let m = &mut *(l as *mut MINMAXINFO);
                let d = GetDpiForWindow(hwnd).max(96) as i32;
                m.ptMinTrackSize = POINT {
                    x: 480 * d / 96,
                    y: 570 * d / 96,
                };
                return 0;
            }
            WM_DPICHANGED => {
                let d = (w & 0xffff) as i32;
                STATE.with(|s| {
                    if let Some(ui) = s.borrow_mut().as_mut() {
                        ui.renderer.set_dpi(d);
                    }
                });
                let r = &*(l as *const windows_sys::Win32::Foundation::RECT);
                SetWindowPos(
                    hwnd,
                    null_mut(),
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            WM_LBUTTONUP => {
                let mut r = std::mem::zeroed();
                GetClientRect(hwnd, &mut r);
                let x = l as u16 as i16 as i32;
                let y = (l >> 16) as i16 as i32;
                if y >= r.bottom - 46 * GetDpiForWindow(hwnd) as i32 / 96 {
                    match x * 3 / r.right.max(1) {
                        0 => page(hwnd, false),
                        1 => page(hwnd, true),
                        _ => settings(hwnd),
                    }
                }
            }
            WM_KEYDOWN if w == 0x31 || w == 0x32 || w == 0x53 => match w {
                0x31 => page(hwnd, false),
                0x32 => page(hwnd, true),
                _ => settings(hwnd),
            },
            WM_COMMAND if (100..=160).contains(&(w as u32)) => configure(hwnd, w as u32),
            WM_SIZE => {
                if IsWindowVisible(hwnd) != 0 {
                    STATE.with(|s| {
                        if let Some(ui) = s.borrow().as_ref() {
                            ui.monitor.panel(w as u32 != SIZE_MINIMIZED);
                        }
                    });
                }
                let readout = STATE.with(|state| state.borrow().as_ref().map(|ui| ui.readout));
                if let Some(readout) = readout {
                    layout(hwnd, readout);
                }
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                let dc = w as HDC;
                let (fg, bg) = STATE.with(|s| {
                    s.borrow()
                        .as_ref()
                        .map_or((0, 0xffffff), |ui| (ui.palette.fg, ui.palette.card))
                });
                SetTextColor(dc, fg);
                SetBkColor(dc, bg);
                SetDCBrushColor(dc, bg);
                return GetStockObject(DC_BRUSH) as LRESULT;
            }
            WM_COMMAND if (w & 0xffff) as u32 == EXIT => {
                DestroyWindow(hwnd);
            }
            WM_CLOSE => {
                ShowWindow(hwnd, SW_HIDE);
            }
            WM_DESTROY => {
                let mut data = tray_data(hwnd);
                data.uFlags = 0;
                Shell_NotifyIconW(NIM_DELETE, &data);
                STATE.with(|state| {
                    if let Some(mut ui) = state.borrow_mut().take() {
                        let _ = ui.monitor.stop();
                        if !ui.icon.is_null() {
                            DestroyIcon(ui.icon);
                        }
                        if !ui.font.is_null() {
                            DeleteObject(ui.font);
                        }
                    }
                });
                PostQuitMessage(0);
            }
            _ => {
                let restore = STATE.with(|state| {
                    state.borrow().as_ref().and_then(|ui| {
                        (ui.restore_message == message && message != 0)
                            .then_some((ui.icon, ui.status.unwrap_or(TrayState::Unknown).label()))
                    })
                });
                if let Some((icon, label)) = restore {
                    tray_icon(hwnd, icon, label, NIM_ADD);
                }
                return DefWindowProcW(hwnd, message, w, l);
            }
        }
    }
    0
}

unsafe fn layout(hwnd: HWND, readout: HWND) {
    unsafe {
        let mut rect = std::mem::zeroed();
        if GetClientRect(hwnd, &mut rect) != 0 {
            let d = GetDpiForWindow(hwnd).max(96) as i32;
            MoveWindow(
                readout,
                16 * d / 96,
                50 * d / 96,
                rect.right - 32 * d / 96,
                (rect.bottom - 104 * d / 96).max(1),
                1,
            );
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

unsafe fn open_panel(hwnd: HWND) {
    unsafe {
        ShowWindow(hwnd, SW_RESTORE);
        refresh(hwnd);
        SetForegroundWindow(hwnd);
    }
}

unsafe fn popup(hwnd: HWND) {
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(
            menu,
            MF_STRING,
            OPEN as usize,
            wide("Open LotusPulse").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        AppendMenuW(menu, MF_STRING, EXIT as usize, wide("Quit").as_ptr());
        let mut cursor = POINT::default();
        GetCursorPos(&mut cursor);
        SetForegroundWindow(hwnd);
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
            cursor.x,
            cursor.y,
            0,
            hwnd,
            null(),
        ) as u32;
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        match choice {
            OPEN => open_panel(hwnd),
            EXIT => {
                DestroyWindow(hwnd);
            }
            _ => {}
        }
    }
}

unsafe fn refresh(hwnd: HWND) {
    unsafe {
        let visible = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
        let view = STATE.with(|state| {
            let mut state = state.borrow_mut();
            let ui = state.as_mut()?;
            if let Some(snapshot) = ui.monitor.latest() {
                if ui.details
                    && !ui.snapshot.active_events.is_empty()
                    && snapshot.active_events.len() < ui.snapshot.active_events.len()
                {
                    ui.replay = history::nearest(&ui.data, snapshot.active_events.clone(), None)
                        .ok()
                        .flatten();
                }
                ui.renderer.chart.record(&snapshot);
                ui.snapshot = snapshot;
                let health = health(&ui.snapshot);
                if ui.status != Some(health) {
                    let icon = indicator(health);
                    if tray_icon(hwnd, icon, health.label(), NIM_MODIFY) {
                        if !ui.icon.is_null() {
                            DestroyIcon(ui.icon);
                        }
                        ui.icon = icon;
                        ui.status = Some(health);
                    } else if !icon.is_null() {
                        DestroyIcon(icon);
                    }
                }
                let at = ui.snapshot.disk_alert.last_alert_at;
                let recent =
                    at.is_some_and(|time| ui.snapshot.reading.sampled_at.saturating_sub(time) < 10);
                if at != ui.last_disk_alert
                    && (!ui.first_sample || recent)
                    && ui.snapshot.disk_alert.low
                {
                    notify_disk(hwnd, &ui.snapshot);
                }
                ui.last_disk_alert = at;
                ui.first_sample = false;
            }
            (visible && ui.details).then(|| {
                let mut contents = std::mem::take(&mut ui.detail_text);
                contents.0.clear();
                render(&ui.snapshot, ui.replay.as_ref(), &mut contents);
                contents.0.push(0);
                (ui.readout, contents)
            })
        });
        if visible {
            InvalidateRect(hwnd, null(), 0);
        }
        if let Some((readout, text)) = view {
            let line = SendMessageW(readout, EM_GETFIRSTVISIBLELINE, 0, 0);
            SetWindowTextW(readout, text.0.as_ptr());
            STATE.with(|state| {
                if let Some(ui) = state.borrow_mut().as_mut() {
                    ui.detail_text = text;
                }
            });
            if line > 0 {
                SendMessageW(readout, EM_LINESCROLL, 0, line);
            }
            UpdateWindow(readout);
        }
    }
}

fn health(s: &Snapshot) -> TrayState {
    if s.notice.is_some() || s.reading.sampled_at == 0 {
        TrayState::Unknown
    } else if s.pressure.contains(&Cause::GpuHeat) {
        TrayState::Hot
    } else if s.disk_alert.low {
        TrayState::Warning
    } else if !s.pressure.is_empty() {
        TrayState::Pressure
    } else if s.reading.cpu_pct.is_none()
        || s.reading.commit_pct.is_none()
        || s.reading.gpu.as_ref().and_then(|g| g.used_gb).is_none()
    {
        TrayState::Unknown
    } else if !s.holders.is_empty()
        || s.reading.cpu_pct.is_some_and(|n| n >= 55.0)
        || s.reading
            .gpu
            .as_ref()
            .and_then(|g| g.utilization_pct)
            .is_some_and(|n| n >= 55.0)
    {
        TrayState::Busy
    } else {
        TrayState::Ready
    }
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..NOTIFYICONDATAW::default()
    }
}

fn copy_wide(target: &mut [u16], text: &str) {
    let limit = target.len() - 1;
    for (dest, value) in target.iter_mut().take(limit).zip(text.encode_utf16()) {
        *dest = value;
    }
}

unsafe fn tray_icon(hwnd: HWND, icon: HICON, label: &str, action: u32) -> bool {
    let mut data = tray_data(hwnd);
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = TRAY;
    data.hIcon = icon;
    copy_wide(&mut data.szTip, &format!("LotusPulse · {label}"));
    unsafe { Shell_NotifyIconW(action, &data) != 0 }
}

unsafe fn notify_disk(hwnd: HWND, s: &Snapshot) {
    let mut data = tray_data(hwnd);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_WARNING;
    copy_wide(&mut data.szInfoTitle, "LotusPulse · Low disk space");
    copy_wide(
        &mut data.szInfo,
        &format!(
            "{} has {} GiB free.",
            s.reading.disk_volume,
            metric(s.reading.disk_free_gb, 1)
        ),
    );
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &data);
    }
}

fn icon_planes(state: TrayState) -> ([u8; 32], [u8; 16 * 16 * 4]) {
    let mut mask = [0xff_u8; 32];
    let mut colors = [0_u8; 16 * 16 * 4];
    let (r, g, b) = state.rgb();
    let pulse = [8, 8, 8, 8, 6, 3, 7, 11, 10, 8, 8, 8, 8, 8, 8, 8];
    for (x, y) in (0..16_usize).flat_map(|y| (0..16).map(move |x| (x, y))) {
        let (dx, dy) = (2 * x as i32 - 15, 2 * y as i32 - 15);
        if dx * dx + dy * dy > 226 {
            continue;
        }
        let row = 15 - y;
        mask[row * 2 + x / 8] &= !(1 << (7 - x % 8));
        let line = (3..=12).contains(&x)
            && (pulse[x].min(pulse[x - 1])..=pulse[x].max(pulse[x - 1])).contains(&y);
        let offset = 4 * (row * 16 + x);
        let color = if line {
            [248, 250, 251, 255]
        } else {
            [b, g, r, 255]
        };
        colors[offset..offset + 4].copy_from_slice(&color);
    }
    (mask, colors)
}

unsafe fn indicator(state: TrayState) -> HICON {
    let (mask, colors) = icon_planes(state);
    unsafe {
        CreateIcon(
            GetModuleHandleW(null()),
            16,
            16,
            1,
            32,
            mask.as_ptr(),
            colors.as_ptr(),
        )
    }
}

#[cfg(test)]
mod icon_tests {
    use super::*;
    #[test]
    fn states_have_distinct_visible_glyphs() {
        let states = [
            TrayState::Ready,
            TrayState::Busy,
            TrayState::Hot,
            TrayState::Pressure,
        ];
        let colors = states.map(|state| icon_planes(state).1);
        for (i, color) in colors.iter().enumerate() {
            assert!(color.chunks_exact(4).any(|p| p[3] == 255));
            assert!(!colors[..i].contains(color));
        }
        if let Some(path) = std::env::var_os("LOTUSPULSE_ICON_PROOF") {
            let pixels: Vec<u8> = colors.into_iter().flatten().collect();
            std::fs::write(path, pixels).unwrap();
        }
    }
}

struct Metric(Option<f64>, usize);
impl std::fmt::Display for Metric {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(n) => write!(f, "{:.*}", self.1, n),
            None => f.write_str("—"),
        }
    }
}

fn metric(value: Option<f64>, digits: usize) -> Metric {
    Metric(value, digits)
}

unsafe fn paint(hwnd: HWND, dc: HDC) {
    unsafe {
        let mut r = std::mem::zeroed();
        GetClientRect(hwnd, &mut r);
        STATE.with(|s| {
            if let Some(ui) = s.borrow_mut().as_mut() {
                ui.renderer.paint(
                    dc,
                    (r.right, r.bottom),
                    &ui.palette,
                    &ui.snapshot,
                    ui.details,
                );
            }
        });
    }
}

unsafe fn title_theme(hwnd: HWND, dark: bool) {
    let value = i32::from(dark);
    unsafe {
        DwmSetWindowAttribute(hwnd, 20, (&value as *const i32).cast(), 4);
    }
}

unsafe fn apply_theme(hwnd: HWND) {
    let dark = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let ui = s.as_mut()?;
        let dark = preferences::dark(ui.config.theme);
        ui.palette = Palette::new(dark);
        Some(dark)
    });
    if let Some(dark) = dark {
        unsafe {
            title_theme(hwnd, dark);
            InvalidateRect(hwnd, null(), 1);
        }
    }
}

unsafe fn page(hwnd: HWND, detail: bool) {
    let control = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let ui = s.as_mut()?;
        ui.details = detail;
        if detail {
            ui.replay = history::nearest(&ui.data, ui.snapshot.active_events.clone(), None)
                .ok()
                .flatten();
        }
        Some(ui.readout)
    });
    unsafe {
        if let Some(control) = control {
            ShowWindow(control, if detail { SW_SHOWNA } else { SW_HIDE });
            refresh(hwnd);
        }
    }
}

unsafe fn settings(hwnd: HWND) {
    let Some(cfg) = STATE.with(|s| s.borrow().as_ref().map(|ui| ui.config.clone())) else {
        return;
    };
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let group = |name: &str, items: &[(u32, String, bool)]| {
            let sub = CreatePopupMenu();
            for (id, label, selected) in items {
                AppendMenuW(
                    sub,
                    MF_STRING | if *selected { MF_CHECKED } else { 0 },
                    *id as usize,
                    wide(label).as_ptr(),
                );
            }
            AppendMenuW(menu, MF_POPUP, sub as usize, wide(name).as_ptr());
        };
        group(
            "Appearance",
            &[
                (100, "Use Windows theme".into(), cfg.theme == Theme::System),
                (101, "Light".into(), cfg.theme == Theme::Light),
                (102, "Dark".into(), cfg.theme == Theme::Dark),
            ],
        );
        group(
            "Sample interval while closed",
            &[2, 4, 8].map(|v| {
                (
                    110 + v,
                    format!("{v} seconds"),
                    cfg.sample_seconds == v as u64,
                )
            }),
        );
        group(
            "GPU heat threshold",
            &[75, 80, 85, 90].map(|n| {
                (
                    120 + (n - 75) / 5,
                    format!("{n} °C"),
                    cfg.gpu_heat_c == n as f64,
                )
            }),
        );
        group(
            "Memory commit limit",
            &[80, 85, 90, 95].map(|n| {
                (
                    130 + (n - 80) / 5,
                    format!("{n}%"),
                    cfg.limits.commit_pct == n as f64,
                )
            }),
        );
        group(
            "VRAM limit",
            &[80, 85, 90, 95].map(|n| {
                (
                    140 + (n - 80) / 5,
                    format!("{n}%"),
                    cfg.limits.vram_pct == n as f64,
                )
            }),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
        let login = preferences::login_enabled();
        let flags = match login {
            Ok(true) => MF_CHECKED,
            Ok(false) => 0,
            Err(_) => MF_GRAYED,
        };
        AppendMenuW(
            menu,
            MF_STRING | flags,
            150,
            wide("Start at login").as_ptr(),
        );
        let mut r = std::mem::zeroed();
        GetClientRect(hwnd, &mut r);
        let mut at = POINT {
            x: r.right - 12,
            y: r.bottom - 40,
        };
        windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut at);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN | TPM_RIGHTALIGN,
            at.x,
            at.y,
            0,
            hwnd,
            null(),
        ) as u32;
        DestroyMenu(menu);
        if id != 0 {
            configure(hwnd, id);
        }
    }
}

unsafe fn configure(hwnd: HWND, id: u32) {
    let result: Result<()> = (|| {
        if id == 150 {
            return preferences::set_login(!preferences::login_enabled()?);
        }
        STATE.with(|s| -> Result<()> {
            let mut s = s.borrow_mut();
            let Some(ui) = s.as_mut() else {
                return Ok(());
            };
            let mut cfg = Config::read(&ui.data)?;
            match id {
                100 => cfg.theme = Theme::System,
                101 => cfg.theme = Theme::Light,
                102 => cfg.theme = Theme::Dark,
                112 | 114 | 118 => cfg.sample_seconds = (id - 110) as u64,
                120..=123 => cfg.gpu_heat_c = (75 + 5 * (id - 120)) as f64,
                130..=133 => cfg.limits.commit_pct = (80 + 5 * (id - 130)) as f64,
                140..=143 => cfg.limits.vram_pct = (80 + 5 * (id - 140)) as f64,
                _ => return Ok(()),
            }
            cfg.save(&ui.data)?;
            ui.monitor.configure(cfg.clone());
            ui.config = cfg;
            Ok(())
        })
    })();
    unsafe {
        if let Err(e) = result {
            MessageBoxW(
                hwnd,
                wide(&e.to_string()).as_ptr(),
                wide("LotusPulse settings").as_ptr(),
                MB_ICONERROR,
            );
        } else {
            apply_theme(hwnd);
        }
    }
}

#[derive(Default)]
struct DetailText(Vec<u16>);

impl Write for DetailText {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        for unit in text.encode_utf16() {
            if unit == 10 {
                self.0.push(13);
            }
            self.0.push(unit);
        }
        Ok(())
    }
}

fn render(s: &Snapshot, replay: Option<&Event>, body: &mut DetailText) {
    if let Some(notice) = &s.notice {
        let _ = write!(body, "Sampler stopped\n{notice}");
        return;
    }
    let r = &s.reading;
    if r.sampled_at == 0 {
        let _ = body.write_str("Waiting for the first sensor sample…");
        return;
    }
    let m = |v| metric(v, 1);

    let _ = writeln!(body, "\n{}", health(s).label());
    if let Some(e) = s
        .active_events
        .iter()
        .chain(replay)
        .max_by_key(|e| (e.end, e.peak_at))
    {
        let _ = writeln!(body, "\nLatest event   ·   {}", e.cause.label());
        if let Some(time) = chrono::DateTime::from_timestamp(e.peak_at as i64, 0) {
            use chrono::Timelike;
            let local = time.with_timezone(&chrono::Local);
            let _ = writeln!(
                body,
                "Peak {:02}:{:02}:{:02}   ·   duration {} s",
                local.hour(),
                local.minute(),
                local.second(),
                e.end.saturating_sub(e.start)
            );
        }
        let _ = writeln!(
            body,
            "Commit {}%  ·  GPU {} °C  ·  VRAM {} GiB",
            m(e.peak.commit_pct),
            m(e.peak.gpu.as_ref().and_then(|g| g.temp_c)),
            m(e.peak.gpu.as_ref().and_then(|g| g.used_gb))
        );
        for model in &e.models {
            let _ = writeln!(body, "{} · {} GiB at peak", model.name, m(model.vram_gb));
        }
        if let Some(top) = e.activity.top_memory.first() {
            let _ = writeln!(
                body,
                "Largest process   {} · {:.2} GiB",
                top.name, top.working_set_gb
            );
        }
    } else {
        let _ = writeln!(body, "\nLATEST EVENT\nNo pressure events recorded");
    }
    for cause in &s.pressure {
        let _ = writeln!(body, "{}", cause.label());
    }
    let gpu = r.gpu.as_ref();
    let _ = writeln!(
        body,
        "\nHARDWARE\nCPU    {}%   ·   {} MHz",
        m(r.cpu_pct),
        metric(r.cpu_mhz, 0)
    );
    if let Some(temp) = r.cpu_temp_c {
        let _ = write!(body, "CPU package {temp:.1} °C");
    } else {
        let _ = body.write_str("CPU stress proxy");
    }
    let _ = writeln!(
        body,
        "   ·   {}   ·   {}",
        r.cpu_stress.as_deref().unwrap_or("Utility unavailable"),
        r.power_plan.as_deref().unwrap_or("Power plan unavailable")
    );
    let _ = writeln!(
        body,
        "{}    {} °C   ·   {} W   ·   {}% utilization",
        gpu.and_then(|g| g.name.as_deref()).unwrap_or("GPU"),
        m(gpu.and_then(|g| g.temp_c)),
        m(gpu.and_then(|g| g.power_w)),
        m(gpu.and_then(|g| g.utilization_pct))
    );
    let _ = writeln!(
        body,
        "VRAM   {} / {} GiB",
        m(gpu.and_then(|g| g.used_gb)),
        m(gpu.and_then(|g| g.total_gb))
    );
    let _ = writeln!(
        body,
        "Commit   {} / {} GiB ({}%)   ·   {} GiB RAM available",
        m(r.commit_gb),
        m(r.commit_limit_gb),
        m(r.commit_pct),
        m(r.available_gb)
    );
    let _ = writeln!(
        body,
        "{}    {} / {} GiB free   ·   {} MB/s",
        r.disk_volume,
        m(r.disk_free_gb),
        m(r.disk_total_gb),
        m(r.disk_mb_s)
    );

    let status = s.keep_awake.as_ref().map_or("Unavailable", |k| {
        match (
            k.error.is_some(),
            k.active,
            k.holding_slots,
            k.active_agent,
            k.idle_grace,
        ) {
            (true, _, _, _, _) => "Windows power request failed",
            (_, false, _, _, _) => "Idle",
            (_, _, true, true, _) => "On · holds and agent activity",
            (_, _, true, _, _) => "On · active holds",
            (_, _, _, true, _) => "On · agent activity",
            (_, _, _, _, true) => "On · idle grace",
            _ => "On",
        }
    });
    let _ = writeln!(body, "\nKEEP AWAKE    {status}\n\nRESOURCE HOLDS");
    if s.holders.is_empty() {
        let _ = writeln!(body, "No active holds");
    }
    for h in &s.holders {
        let min = h.expires_at.saturating_sub(r.sampled_at).div_ceil(60);
        let _ = writeln!(
            body,
            "{} · {} ({} min)\n  {:.1} GiB VRAM · {:.1} GiB RAM · {:.1}% CPU",
            h.agent, h.reason, min, h.budget.vram_gb, h.budget.ram_gb, h.budget.cpu_pct
        );
    }
    let _ = writeln!(body, "\nDETECTED MODELS");
    if s.ollama_available == Some(false) {
        let _ = writeln!(body, "Ollama status unavailable");
    }
    if s.models.is_empty() {
        let _ = writeln!(body, "No model signatures detected");
    }
    for model in &s.models {
        let _ = writeln!(
            body,
            "{} · {} · {} GiB VRAM",
            model.name,
            model.runtime,
            m(model.vram_gb)
        );
    }
    let _ = writeln!(body, "\nDUPLICATE MCP PROCESSES");
    if s.duplicates.is_empty() {
        let _ = writeln!(body, "No duplicate MCP groups detected");
    }
    for group in &s.duplicates {
        let _ = writeln!(
            body,
            "{} · {} instances · {:.2} GiB working set",
            group.server, group.instances, group.working_set_gb
        );
    }
    let _ = writeln!(body, "\nSTORAGE HOT SPOTS");
    match &s.storage {
        Some(report) => {
            if report.partial {
                let _ = writeln!(body, "Partial scan · sizes are lower bounds");
            }
            for folder in &report.folders {
                let _ = writeln!(body, "{} · {:.2} GiB", folder.path, folder.estimated_gb);
            }
        }
        None => {
            let _ = writeln!(body, "Scanning folder sizes…");
        }
    }
    if !r.unavailable.is_empty() {
        let _ = writeln!(body, "\nUNAVAILABLE COUNTERS");
        for warning in &r.unavailable {
            let _ = writeln!(body, "{warning}");
        }
    }
}
