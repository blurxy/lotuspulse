#![windows_subsystem = "windows"]

mod alerts;
mod connect;
mod dashboard;
mod details;
mod fleet;
mod launch;
mod palette;
mod panel_input;
mod panels;
mod preferences;
mod skins;
mod tray;

use alerts::Alerts;
use dashboard::Renderer;
use launch::{Action, Handoff};
use lotuspulse_core::instance::{Instance, window_class};
use lotuspulse_core::monitor::{Monitor, Snapshot};
use lotuspulse_core::{
    Config, SkinId, Theme,
    history::{self, Event},
};
use lotuspulse_core::{Result, notifications::Preferences, wide};
use palette::Palette;
use panel_input::*;
use panels::{Action as RowAction, Connect, Job, List};
use std::{
    cell::RefCell,
    mem::size_of,
    ptr::{null, null_mut},
};
use std::{path::PathBuf, sync::mpsc};
use tray::{Icons, StableState, Taskbar, TrayState, health};
use windows_sys::Win32::Graphics::{
    Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DwmSetWindowAttribute,
    },
    Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
    Graphics::Gdi::HDC,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::WM_MOUSELEAVE,
        HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, GetDpiForWindow,
            SetProcessDpiAwarenessContext,
        },
        Input::KeyboardAndMouse::{
            GetKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_SHIFT,
        },
        Shell::{
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE,
            NIM_MODIFY, NIN_BALLOONUSERCLICK, NOTIFYICONDATAW,
            SetCurrentProcessExplicitAppUserModelID, Shell_NotifyIconW,
        },
        WindowsAndMessaging::*,
    },
};

const SAMPLE: u32 = WM_APP + 1;
const TRAY: u32 = WM_APP + 2;
const CONNECTION: u32 = WM_APP + 3;
const FLEET_UPDATE: u32 = WM_APP + 5;
const ACTION_RESULT: u32 = WM_APP + 4;
const CONNECT_MENU: u32 = 174;
const APPEARANCE_MENU: u32 = 175;
const SLOT_NOTICES: u32 = 176;
const OPEN: u32 = 1;
const EXIT: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Panel {
    Overview,
    Details,
    Connect,
    Appearance,
    Fleet,
}

impl Panel {
    const NAVIGATION: [(Self, &'static str); 5] = [
        (Self::Overview, "Overview"),
        (Self::Details, "Details"),
        (Self::Connect, "Connect"),
        (Self::Fleet, "Fleet"),
        (Self::Appearance, "Settings"),
    ];

    fn monitor(self) -> Option<bool> {
        match self {
            Self::Overview => Some(false),
            Self::Details => Some(true),
            _ => None,
        }
    }
}

struct Ui {
    monitor: Monitor,
    renderer: Renderer,
    palette: Palette,
    data: PathBuf,
    config: Config,
    panel: Panel,
    dark: bool,
    taskbar: Taskbar,
    icons: Icons,
    shelf: StableState,
    tip: String,
    connect: Connect,
    fleet: fleet::View,
    list: List,
    action_reply: Option<mpsc::Receiver<Result<()>>>,
    quit_when_ready: bool,
    replay: Option<Event>,
    snapshot: Snapshot,
    icon: HICON,
    restore_message: u32,
    handoff_message: u32,
    notifications: Preferences,
    alerts: Alerts,
}

thread_local! {
    static STATE: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn main() {
    if let Err(error) = unsafe { run() } {
        eprintln!("LotusPulse: {error}");
        std::process::exit(1);
    }
}

unsafe fn run() -> Result<()> {
    let (action, data) = launch::options()?;
    let class = window_class(&data);
    let handoff_message = launch::message();
    if handoff_message == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if action == Action::Quit {
        return if Instance::running(&data)? {
            launch::send(&class, handoff_message, Handoff::Quit)
        } else {
            launch::quit_legacy(&data)
        };
    }
    let Some(_instance) = Instance::start(&data)? else {
        let command = if action == Action::Show {
            Handoff::Show
        } else {
            Handoff::AlreadyRunning
        };
        return launch::send(&class, handoff_message, command);
    };
    unsafe {
        let app_id = SetCurrentProcessExplicitAppUserModelID(wide(launch::APP_ID).as_ptr());
        if app_id < 0 {
            return Err(format!("Could not set LotusPulse's app ID (HRESULT {app_id:#x})").into());
        }
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        let class = wide(&class);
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
        let system_dpi = GetDpiForSystem().max(96) as i32;
        let mut work = windows_sys::Win32::Foundation::RECT::default();
        let height = if SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            (&mut work as *mut windows_sys::Win32::Foundation::RECT).cast(),
            0,
        ) != 0
        {
            (666 * system_dpi / 96).min(work.bottom - work.top)
        } else {
            666 * system_dpi / 96
        };
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("LotusPulse").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            570 * system_dpi / 96,
            height,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return Err(std::io::Error::last_os_error().into());
        }
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;

        let window = hwnd as usize;
        let config = Config::read(&data)?;
        let first_run = data.join("connect-apps-seen");
        let onboarding = connect::binary().is_ok_and(|path| path.is_file()) && !first_run.exists();
        let notifications = Preferences::read(&data).unwrap_or_default();
        let skin = skins::get(config.skin());
        let dark = preferences::dark(config.mode());
        let palette = Palette::high_contrast().unwrap_or(skin.palette[usize::from(dark)]);
        title_theme(hwnd, dark, &palette);
        let monitor = Monitor::start(data.clone(), move || {
            PostMessageW(window as HWND, SAMPLE, 0, 0);
        })?;
        let restore_message = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        let taskbar = Taskbar::current();
        let mut icons = Icons::default();
        let icon = icons.get(
            skin,
            TrayState::Unknown,
            taskbar.size,
            taskbar.colors(
                skin,
                TrayState::Unknown,
                palette.contrast.then_some(palette),
            ),
        );
        let [small, large] = window_icons(&mut icons, config.skin(), dpi, &palette, taskbar);
        STATE.with(|state| {
            *state.borrow_mut() = Some(Ui {
                monitor,
                data,
                config,
                palette,
                renderer: Renderer::new(dpi, skin),
                panel: Panel::Overview,
                dark,
                taskbar,
                icons,
                shelf: StableState::default(),
                tip: TrayState::Unknown.label().into(),
                connect: Connect::new(),
                fleet: fleet::View::default(),
                list: List::default(),
                action_reply: None,
                quit_when_ready: false,
                replay: None,
                snapshot: Snapshot::default(),
                icon,
                restore_message,
                handoff_message,
                notifications,
                alerts: Alerts::default(),
            })
        });
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, large as isize);
        if !tray_icon(hwnd, icon, TrayState::Unknown.label(), NIM_ADD) {
            DestroyWindow(hwnd);
            return Err("Windows notification area did not accept the tray icon".into());
        }
        if onboarding {
            show_connect(hwnd, None);
            open_panel(hwnd);
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(first_run);
        } else if action == Action::Show {
            open_panel(hwnd);
        }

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
            CONNECTION => connection_ready(hwnd),
            FLEET_UPDATE => fleet::updated(hwnd),
            ACTION_RESULT => action_ready(hwnd),
            TRAY if l as u32 == WM_LBUTTONUP => open_panel(hwnd),
            TRAY if l as u32 == WM_RBUTTONUP => popup(hwnd),
            TRAY if l as u32 == NIN_BALLOONUSERCLICK => {
                page(hwnd, true);
                open_panel(hwnd);
            }
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                paint(hwnd, dc);
                EndPaint(hwnd, &ps);
            }
            WM_PRINTCLIENT => paint(hwnd, w as HDC),
            WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE | WM_DISPLAYCHANGE => {
                apply_theme(hwnd)
            }
            WM_SHOWWINDOW => {
                STATE.with(|s| {
                    if let Some(ui) = s.borrow_mut().as_mut() {
                        ui.monitor
                            .panel(if w != 0 { ui.panel.monitor() } else { None });
                        ui.fleet.visible(
                            hwnd,
                            &ui.data,
                            w != 0 && IsIconic(hwnd) == 0 && ui.panel == Panel::Fleet,
                        );
                        if w == 0 {
                            ui.renderer.release_buffer();
                        }
                    }
                });
                return DefWindowProcW(hwnd, message, w, l);
            }
            WM_GETMINMAXINFO => {
                let m = &mut *(l as *mut MINMAXINFO);
                let d = GetDpiForWindow(hwnd).max(96) as i32;
                m.ptMinTrackSize = POINT {
                    x: 396 * d / 96,
                    y: 330 * d / 96,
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
                apply_theme(hwnd);
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE | WM_MOUSELEAVE | WM_MOUSEWHEEL => {
                if !list_mouse(hwnd, message, w, l) && message == WM_LBUTTONUP {
                    let (width, height) = client_size(hwnd);
                    let (x, y) = mouse_point(hwnd, l);
                    if y >= height - 46 && (0..width).contains(&x) {
                        let column = x as usize * Panel::NAVIGATION.len() / width as usize;
                        match Panel::NAVIGATION[column].0 {
                            Panel::Overview => page(hwnd, false),
                            Panel::Details => page(hwnd, true),
                            Panel::Connect => show_connect(hwnd, None),
                            Panel::Appearance => show_appearance(hwnd),
                            Panel::Fleet => fleet::open(hwnd),
                        }
                    }
                }
            }
            WM_KEYDOWN => {
                if !list_key(hwnd, w) {
                    match w {
                        0x31 => page(hwnd, false),
                        0x32 => page(hwnd, true),
                        0x33 => show_connect(hwnd, None),
                        0x34 => fleet::open(hwnd),
                        0x35 => show_appearance(hwnd),
                        0x53 => settings(hwnd),
                        _ => return DefWindowProcW(hwnd, message, w, l),
                    }
                }
            }
            WM_KEYUP if w == 0x20 || w == 0x0d => {
                list_key_up(hwnd);
            }
            WM_KILLFOCUS => {
                STATE.with(|s| {
                    if let Some(ui) = s.borrow_mut().as_mut() {
                        ui.list.pressed = None;
                    }
                });
                InvalidateRect(hwnd, null(), 0);
            }
            WM_COMMAND if (100..=SLOT_NOTICES).contains(&(w as u32)) => configure(hwnd, w as u32),
            WM_SIZE => {
                if IsWindowVisible(hwnd) != 0 {
                    STATE.with(|s| {
                        if let Some(ui) = s.borrow_mut().as_mut() {
                            ui.fleet.visible(
                                hwnd,
                                &ui.data,
                                w as u32 != SIZE_MINIMIZED && ui.panel == Panel::Fleet,
                            );
                            if w as u32 == SIZE_MINIMIZED {
                                ui.renderer.release_buffer();
                            }
                            ui.monitor.panel(if w as u32 == SIZE_MINIMIZED {
                                None
                            } else {
                                ui.panel.monitor()
                            });
                        }
                    });
                }
                clamp_scroll(hwnd);
                InvalidateRect(hwnd, null(), 0);
            }
            WM_COMMAND if (w & 0xffff) as u32 == EXIT => {
                quit(hwnd);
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
                    }
                });
                PostQuitMessage(0);
            }
            _ => {
                let handoff = STATE.with(|state| {
                    state
                        .borrow()
                        .as_ref()
                        .is_some_and(|ui| ui.handoff_message == message)
                });
                if handoff {
                    match Handoff::parse(w, l) {
                        Some(Handoff::AlreadyRunning | Handoff::Show) => open_panel(hwnd),
                        Some(Handoff::Quit) => quit(hwnd),
                        None => {}
                    }
                    return 0;
                }
                STATE.with(|state| {
                    if let Some(ui) = state.borrow_mut().as_mut()
                        && ui.restore_message == message
                        && message != 0
                    {
                        ui.taskbar = Taskbar::current();
                        update_tray(hwnd, ui, NIM_ADD);
                    }
                });
                return DefWindowProcW(hwnd, message, w, l);
            }
        }
    }
    0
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
            EXIT => quit(hwnd),
            _ => {}
        }
    }
}

unsafe fn refresh(hwnd: HWND) {
    unsafe {
        let visible = IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0;
        if visible {
            let changed = STATE.with(|state| {
                let mut state = state.borrow_mut();
                let Some(ui) = state.as_mut() else {
                    return false;
                };
                if !preferences::refresh_appearance(&ui.data, &mut ui.config).unwrap_or(false) {
                    return false;
                }
                if ui.panel == Panel::Appearance {
                    ui.list.lines = panels::appearance(&ui.config);
                }
                true
            });
            if changed {
                apply_theme(hwnd);
            }
        }
        STATE.with(|state| {
            let mut state = state.borrow_mut();
            let Some(ui) = state.as_mut() else {
                return;
            };
            if let Some(snapshot) = ui.monitor.latest() {
                if ui.panel == Panel::Details
                    && !ui.snapshot.active_events.is_empty()
                    && snapshot.active_events.len() < ui.snapshot.active_events.len()
                {
                    ui.replay = history::nearest(&ui.data, snapshot.active_events.clone(), None)
                        .ok()
                        .flatten();
                }
                let sampled_at = snapshot.reading.sampled_at;
                ui.shelf.observe(sampled_at, health(&snapshot));
                ui.snapshot = snapshot;
                update_tray(hwnd, ui, NIM_MODIFY);
                let skin = skins::get(ui.config.skin());
                ui.alerts.observe(
                    &ui.data,
                    &ui.snapshot,
                    &ui.config,
                    ui.notifications,
                    |title, body| {
                        notify(hwnd, title, &(skin.toast_body)(title, body), NIIF_WARNING);
                    },
                );
            }
            if visible && ui.panel == Panel::Fleet {
                ui.fleet.local_sample(&ui.snapshot);
            }
            if visible && ui.panel == Panel::Details {
                ui.list.lines = details::lines(
                    &ui.snapshot,
                    ui.replay.as_ref(),
                    details::heat_log(&ui.data).is_some(),
                    details::cpu_script().is_some(),
                );
            }
        });
        if visible {
            clamp_scroll(hwnd);
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

fn update_tray(hwnd: HWND, ui: &mut Ui, action: u32) {
    let state = ui.shelf.state();
    let skin = skins::get(ui.config.skin());
    let contrast = ui.palette.contrast.then_some(ui.palette);
    let colors = ui.taskbar.colors(skin, state, contrast);
    let icon = ui.icons.get(skin, state, ui.taskbar.size, colors);
    let tip = state.tip(&ui.snapshot);
    if (action == NIM_ADD || ui.icon != icon || ui.tip != tip)
        && !icon.is_null()
        && unsafe { tray_icon(hwnd, icon, &tip, action) }
    {
        ui.icon = icon;
        ui.tip = tip;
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

unsafe fn notify(hwnd: HWND, title: &str, body: &str, flags: u32) {
    let mut data = tray_data(hwnd);
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = flags;
    copy_wide(&mut data.szInfoTitle, title);
    copy_wide(&mut data.szInfo, body);
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &data);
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
                if ui.panel == Panel::Overview {
                    ui.renderer.paint(
                        dc,
                        (r.right, r.bottom),
                        &ui.palette,
                        &ui.snapshot,
                        &ui.config,
                    );
                } else {
                    if ui.panel == Panel::Fleet {
                        ui.list.lines = ui.fleet.lines(ui.config.cpu_heat_c);
                        let h = r.bottom * 96 / GetDpiForWindow(hwnd).max(96) as i32;
                        ui.list.scroll = ui.list.scroll.min(ui.list.max_scroll(h));
                    }
                    ui.renderer.paint_list(
                        dc,
                        (r.right, r.bottom),
                        &ui.palette,
                        &ui.list,
                        ui.panel,
                    );
                }
            }
        });
    }
}

fn window_icons(
    icons: &mut Icons,
    id: SkinId,
    dpi: i32,
    p: &Palette,
    taskbar: Taskbar,
) -> [HICON; 2] {
    let skin = skins::get(id);
    // Ink's three-petal lotus is also its held-slot silhouette. Its ready ring belongs to telemetry.
    let mark = if id == SkinId::LotusInInk {
        TrayState::Held
    } else {
        TrayState::Ready
    };
    let size = (16 * dpi / 96) as u32;
    let caption = icons.get(skin, mark, size, tray::IconColors(p.fg, p.bg, p.fg));
    let shell = icons.get(
        skin,
        mark,
        2 * size,
        taskbar.colors(skin, mark, p.contrast.then_some(*p)),
    );
    [caption, shell]
}

unsafe fn title_theme(hwnd: HWND, dark: bool, palette: &Palette) {
    let system_default = 0xffffffff;
    let colors = if palette.contrast {
        // DWM selects the active and inactive caption colors for the contrast theme.
        [system_default; 3]
    } else {
        [palette.bg, palette.fg, palette.line]
    };
    for (attr, value) in [
        (
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            u32::from(dark && !palette.contrast),
        ),
        (DWMWA_CAPTION_COLOR, colors[0]),
        (DWMWA_TEXT_COLOR, colors[1]),
        (DWMWA_BORDER_COLOR, colors[2]),
    ] {
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attr as u32,
                std::ptr::from_ref(&value).cast(),
                size_of::<u32>() as u32,
            );
        }
    }
}

unsafe fn apply_theme(hwnd: HWND) {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    let appearance = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let ui = s.as_mut()?;
        let skin = skins::get(ui.config.skin());
        ui.dark = preferences::dark(ui.config.mode());
        let palette = Palette::high_contrast().unwrap_or(skin.palette[usize::from(ui.dark)]);
        if ui.palette != palette {
            ui.renderer.clear_artwork();
        }
        ui.palette = palette;
        ui.renderer.appearance(dpi, skin);
        ui.taskbar = Taskbar::current();
        update_tray(hwnd, ui, NIM_MODIFY);
        Some((
            ui.dark,
            ui.palette,
            window_icons(&mut ui.icons, ui.config.skin(), dpi, &palette, ui.taskbar),
        ))
    });
    if let Some((dark, palette, [small, large])) = appearance {
        unsafe {
            SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, small as isize);
            SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, large as isize);
            title_theme(hwnd, dark, &palette);
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

unsafe fn page(hwnd: HWND, detail: bool) {
    let visible = unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 };
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(ui) = s.as_mut() else {
            return;
        };
        let page = if detail {
            Panel::Details
        } else {
            Panel::Overview
        };
        if ui.panel != page {
            ui.list = List::default();
        }
        ui.panel = page;
        ui.fleet.hide();
        if visible {
            ui.monitor.panel(Some(detail));
        }
        if detail {
            ui.replay = history::nearest(&ui.data, ui.snapshot.active_events.clone(), None)
                .ok()
                .flatten();
        }
    });
    unsafe { refresh(hwnd) };
}

unsafe fn settings(hwnd: HWND) {
    let Some((cfg, notifications)) = STATE.with(|s| {
        s.borrow()
            .as_ref()
            .map(|ui| (ui.config.clone(), ui.notifications))
    }) else {
        return;
    };
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        AppendMenuW(
            menu,
            MF_STRING,
            CONNECT_MENU as usize,
            wide("Connect AI apps…").as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());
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
        AppendMenuW(
            menu,
            MF_STRING,
            APPEARANCE_MENU as usize,
            wide("Appearance…").as_ptr(),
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
            "CPU heat threshold",
            &[80, 85, 90, 95, 100].map(|n| {
                (
                    160 + (n - 80) / 5,
                    format!("{n} °C"),
                    cfg.cpu_heat_c == n as f64,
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
        group(
            "Notifications",
            &[
                (170, "Heat".into(), notifications.heat),
                (171, "Memory pressure".into(), notifications.memory),
                (172, "Low disk space".into(), notifications.disk),
                (173, "Claim refused".into(), notifications.claims),
                (
                    SLOT_NOTICES,
                    "Slot granted".into(),
                    notifications.slot_granted,
                ),
            ],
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
    if id == CONNECT_MENU {
        unsafe { show_connect(hwnd, None) };
        return;
    }
    if id == APPEARANCE_MENU {
        unsafe { show_appearance(hwnd) };
        return;
    }
    let result: Result<()> = (|| {
        if id == 150 {
            return preferences::set_login(!preferences::login_enabled()?);
        }
        STATE.with(|s| -> Result<()> {
            let mut s = s.borrow_mut();
            let Some(ui) = s.as_mut() else {
                return Ok(());
            };
            if (170..=173).contains(&id) || id == SLOT_NOTICES {
                let mut notifications = ui.notifications;
                let enabled = match id {
                    170 => &mut notifications.heat,
                    171 => &mut notifications.memory,
                    172 => &mut notifications.disk,
                    SLOT_NOTICES => &mut notifications.slot_granted,
                    _ => &mut notifications.claims,
                };
                *enabled = !*enabled;
                notifications.save(&ui.data)?;
                ui.notifications = notifications;
                return Ok(());
            }
            let cfg = Config::update(&ui.data, |cfg| match id {
                100..=102 => {
                    let mode = [Theme::System, Theme::Light, Theme::Dark][(id - 100) as usize];
                    cfg.theme = mode;
                    cfg.mode = Some(mode);
                }
                112 | 114 | 118 => cfg.sample_seconds = (id - 110) as u64,
                160..=164 => cfg.cpu_heat_c = (80 + 5 * (id - 160)) as f64,
                120..=123 => cfg.gpu_heat_c = (75 + 5 * (id - 120)) as f64,
                130..=133 => cfg.limits.commit_pct = (80 + 5 * (id - 130)) as f64,
                140..=143 => cfg.limits.vram_pct = (80 + 5 * (id - 140)) as f64,
                _ => {}
            })?;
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

unsafe fn show_appearance(hwnd: HWND) {
    STATE.with(|s| {
        if let Some(ui) = s.borrow_mut().as_mut() {
            if ui.panel != Panel::Appearance {
                ui.panel = Panel::Appearance;
                ui.fleet.hide();
                ui.monitor.panel(None);
                ui.list = List::default();
            }
            ui.list.lines = panels::appearance(&ui.config);
        }
    });
    unsafe {
        InvalidateRect(hwnd, null(), 0);
    }
}

unsafe fn change_appearance(hwnd: HWND, skin: Option<SkinId>, mode: Option<Theme>) {
    let result = STATE.with(|s| -> Result<()> {
        if let Some(ui) = s.borrow_mut().as_mut() {
            ui.config = Config::update(&ui.data, |config| {
                if let Some(skin) = skin {
                    config.skin = Some(skin);
                }
                if let Some(mode) = mode {
                    config.theme = mode;
                    config.mode = Some(mode);
                }
            })?;
        }
        Ok(())
    });
    unsafe {
        if let Err(err) = result {
            MessageBoxW(
                hwnd,
                wide(&err.to_string()).as_ptr(),
                wide("LotusPulse appearance").as_ptr(),
                MB_ICONERROR,
            );
        } else {
            apply_theme(hwnd);
            show_appearance(hwnd);
        }
    }
}
