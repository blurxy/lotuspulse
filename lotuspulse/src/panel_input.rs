use super::*;
use lotuspulse_core::slots::Store;
use windows_sys::Win32::System::{
    DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
    Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
};

pub unsafe fn client_size(hwnd: HWND) -> (i32, i32) {
    let mut rect = windows_sys::Win32::Foundation::RECT::default();
    unsafe {
        GetClientRect(hwnd, &mut rect);
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        (rect.right * 96 / dpi, rect.bottom * 96 / dpi)
    }
}

pub unsafe fn mouse_point(hwnd: HWND, l: LPARAM) -> (i32, i32) {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
    (
        (l as i16 as i32) * 96 / dpi,
        ((l >> 16) as i16 as i32) * 96 / dpi,
    )
}

pub unsafe fn clamp_scroll(hwnd: HWND) {
    let height = unsafe { client_size(hwnd) }.1;
    STATE.with(|s| {
        if let Some(ui) = s.borrow_mut().as_mut() {
            ui.list.scroll = ui.list.scroll.clamp(0, ui.list.max_scroll(height));
        }
    });
}

pub unsafe fn show_connect(hwnd: HWND, client: Option<connect::Client>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(ui) = s.as_mut() else {
            return;
        };
        ui.panel = Panel::Connect;
        ui.fleet.hide();
        ui.monitor.panel(None);
        ui.connect.destination = client;
        ui.list = List::default();
        start_job(hwnd, ui, Job::Scan);
    });
    unsafe { InvalidateRect(hwnd, null(), 0) };
}

fn start_job(hwnd: HWND, ui: &mut Ui, job: Job) {
    let window = hwnd as usize;
    ui.connect.start(job, move || unsafe {
        PostMessageW(window as HWND, CONNECTION, 0, 0);
    });
    ui.list.lines = ui.connect.lines();
    ui.list.hover = None;
    ui.list.pressed = None;
}

pub unsafe fn connection_ready(hwnd: HWND) {
    let height = unsafe { client_size(hwnd) }.1;
    let quit = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(ui) = s.as_mut() else {
            return false;
        };
        let feedback = ui.connect.receive();
        if ui.panel == Panel::Connect {
            if let Some(feedback) = feedback {
                ui.list.feedback = Some(feedback);
                ui.list.hover = None;
                ui.list.focused = None;
            }
            ui.list.lines = ui.connect.lines();
            if !ui.connect.busy
                && let Some(client) = ui.connect.destination.take()
            {
                ui.list.focused = ui
                    .list
                    .lines
                    .iter()
                    .find(|line| line.title == client.name())
                    .and_then(|line| line.button.as_ref())
                    .map(|button| button.action.clone());
                ui.list.reveal_focus(height);
            }
        }
        !ui.connect.busy && ui.action_reply.is_none() && ui.quit_when_ready
    });
    unsafe {
        if quit {
            DestroyWindow(hwnd);
        } else {
            clamp_scroll(hwnd);
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

pub unsafe fn quit(hwnd: HWND) {
    let pending = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(ui) = s.as_mut() else {
            return false;
        };
        let pending = ui.connect.busy || ui.action_reply.is_some();
        ui.quit_when_ready = pending;
        pending
    });
    unsafe {
        if pending {
            ShowWindow(hwnd, SW_HIDE);
        } else {
            DestroyWindow(hwnd);
        }
    }
}

pub unsafe fn list_mouse(hwnd: HWND, message: u32, w: WPARAM, l: LPARAM) -> bool {
    let (width, height) = unsafe { client_size(hwnd) };
    let (x, y) = unsafe { mouse_point(hwnd, l) };
    let (handled, dirty, action) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(ui) = s.as_mut() else {
            return (false, false, None);
        };
        if ui.panel == Panel::Overview {
            return (false, false, None);
        }
        let list = &mut ui.list;
        match message {
            WM_MOUSEWHEEL => {
                let delta = (w >> 16) as i16 as i32;
                list.scroll = (list.scroll - delta / 2).clamp(0, list.max_scroll(height));
                list.hover = None;
                (true, true, None)
            }
            WM_MOUSELEAVE => {
                list.hover = None;
                list.pressed = None;
                (true, true, None)
            }
            _ => {
                let target = list
                    .button_at(x, y, width, height)
                    .map(|b| b.action.clone());
                match message {
                    WM_MOUSEMOVE => {
                        let changed = list.hover != target;
                        list.hover = target;
                        (false, changed, None)
                    }
                    WM_LBUTTONDOWN => {
                        if target.is_some() {
                            list.focused = target.clone();
                            list.feedback = None;
                        }
                        list.pressed = target;
                        (true, true, None)
                    }
                    WM_LBUTTONUP => {
                        let pressed = list.pressed.take();
                        let action = pressed.filter(|pressed| Some(pressed) == target.as_ref());
                        (y < height - 46 || action.is_some(), true, action)
                    }
                    _ => (false, false, None),
                }
            }
        }
    });
    unsafe {
        if message == WM_MOUSEMOVE && dirty {
            let mut event = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut event);
        }
        if message == WM_LBUTTONDOWN && handled {
            windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(hwnd);
        }
        if dirty {
            InvalidateRect(hwnd, null(), 0);
        }
        if let Some(action) = action {
            perform(hwnd, action);
        }
    }
    handled
}

pub unsafe fn list_key(hwnd: HWND, key: WPARAM) -> bool {
    let (_, height) = unsafe { client_size(hwnd) };
    let handled = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(ui) = s.as_mut() else {
            return false;
        };
        if ui.panel == Panel::Overview {
            return false;
        }
        let list = &mut ui.list;
        match key {
            0x09 => {
                list.feedback = None;
                list.shift_focus(unsafe { GetKeyState(VK_SHIFT as i32) } < 0, height);
            }
            0x0d | 0x20 => list.pressed = list.focused.clone(),
            0x21 | 0x22 | 0x26 | 0x28 => {
                let delta = match key {
                    0x21 => -(height - panels::TOP - panels::FOOTER),
                    0x22 => height - panels::TOP - panels::FOOTER,
                    0x26 => -48,
                    _ => 48,
                };
                list.scroll = (list.scroll + delta).clamp(0, list.max_scroll(height));
                list.hover = None;
            }
            0x1b => {}
            _ => return false,
        }
        true
    });
    unsafe {
        if handled && key == 0x1b {
            page(hwnd, false);
        } else if handled {
            InvalidateRect(hwnd, null(), 0);
        }
    }
    handled
}

pub unsafe fn list_key_up(hwnd: HWND) {
    let action = STATE.with(|s| {
        s.borrow_mut()
            .as_mut()
            .and_then(|ui| ui.list.pressed.take())
    });
    unsafe {
        if let Some(action) = action {
            perform(hwnd, action);
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

fn confirm(hwnd: HWND, prompt: &str) -> bool {
    unsafe {
        MessageBoxW(
            hwnd,
            wide(prompt).as_ptr(),
            wide("LotusPulse").as_ptr(),
            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
        ) == IDYES
    }
}

unsafe fn perform(hwnd: HWND, action: RowAction) {
    if let RowAction::Fix(client) = action {
        unsafe { show_connect(hwnd, Some(client)) };
        return;
    }
    let selected = STATE.with(|s| {
        s.borrow().as_ref().is_some_and(|ui| {
            ui.list
                .lines
                .iter()
                .filter_map(|line| line.button.as_ref())
                .any(|b| b.action == action)
        })
    });
    if !selected {
        return;
    }

    match action {
        RowAction::Settings => {
            unsafe { settings(hwnd) };
            return;
        }
        RowAction::Done => {
            unsafe { page(hwnd, false) };
            return;
        }
        RowAction::Skin(id) => {
            unsafe { change_appearance(hwnd, Some(id), None) };
            return;
        }
        RowAction::Mode(mode) => {
            unsafe { change_appearance(hwnd, None, Some(mode)) };
            return;
        }
        _ => {}
    }
    let job = match action {
        RowAction::Change(client, change) => {
            if change == connect::Change::Remove
                && !confirm(
                    hwnd,
                    &format!(
                        "Remove the LotusPulse connection from {}? This changes {} only.",
                        client.name(),
                        client.key()
                    ),
                )
            {
                return;
            }
            Some(Job::Edit(client, change))
        }
        RowAction::Retry(client) => Some(Job::Retry(client)),
        RowAction::ConnectAll => {
            let candidates = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .map(|ui| ui.connect.candidates())
                    .unwrap_or_default()
            });
            if candidates.is_empty() {
                return;
            }
            Some(Job::All(candidates))
        }
        _ => None,
    };
    if let Some(job) = job {
        STATE.with(|s| {
            if let Some(ui) = s.borrow_mut().as_mut() {
                ui.list.feedback = None;
                start_job(hwnd, ui, job);
            }
        });
        unsafe {
            InvalidateRect(hwnd, null(), 0);
        }
        return;
    }
    let Some(data) = STATE.with(|s| s.borrow().as_ref().map(|ui| ui.data.clone())) else {
        return;
    };
    let result: Result<&str> = (|| match action {
        RowAction::CopySetup => {
            copy(hwnd, &connect::setup_text(&connect::binary()?))?;
            Ok("T3 Code setup instructions copied.")
        }
        RowAction::Release(id) => {
            if !details::hold_present(&data, &id)? {
                return Ok("This hold has already expired.");
            }
            if !confirm(
                hwnd,
                "Release this live hold? The task can continue without its reservation.",
            ) {
                return Ok("");
            }
            let released = Store::new(&data)?.release(&id)?;
            Ok(if released {
                "Hold released."
            } else {
                "This hold has already expired."
            })
        }
        RowAction::Unload(name) => {
            if STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .is_some_and(|ui| ui.action_reply.is_some())
            }) {
                return Err("An Ollama action is already in progress.".into());
            }
            if !confirm(
                hwnd,
                &format!(
                    "Ask Ollama to unload {name}? Active requests for this model may be affected."
                ),
            ) {
                return Ok("");
            }
            let window = hwnd as usize;
            let (send, receive) = mpsc::channel();
            STATE.with(|s| {
                if let Some(ui) = s.borrow_mut().as_mut() {
                    ui.action_reply = Some(receive);
                }
            });
            std::thread::spawn(move || {
                let _ = send.send(details::unload(&name));
                unsafe {
                    PostMessageW(window as HWND, ACTION_RESULT, 0, 0);
                }
            });
            Ok("Requesting unload from Ollama…")
        }
        RowAction::Config(client) => {
            let path = client.path().ok_or("The client profile is unavailable.")?;
            let folder = path
                .parent()
                .filter(|p| p.is_dir())
                .ok_or("The client configuration folder is unavailable.")?;
            details::open(hwnd, "open", &folder.to_string_lossy(), None)?;
            Ok("Opened the client config folder.")
        }
        RowAction::CpuSetup => {
            if !confirm(
                hwnd,
                "Open CPU temperature setup? Windows will ask you to approve the administrator prompt.",
            ) {
                return Ok("");
            }
            let script =
                details::cpu_script().ok_or("Install LotusPulse to use CPU temperature setup.")?;
            let system = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .ok_or("Windows system directory is unavailable.")?;
            let powershell = system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
            let arguments = format!(
                r#"-NoProfile -ExecutionPolicy Bypass -File "{}""#,
                script.display()
            );
            details::open(
                hwnd,
                "runas",
                &powershell.to_string_lossy(),
                Some(&arguments),
            )?;
            Ok("CPU setup opened. Watch for its first reading.")
        }
        RowAction::HeatLog => {
            let file = details::heat_log(&data).ok_or("No saved heat events are available yet.")?;
            let system = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .ok_or("Windows system directory is unavailable.")?;
            let notepad = system.join(r"System32\notepad.exe");
            details::open(
                hwnd,
                "open",
                &notepad.to_string_lossy(),
                Some(&format!(r#""{}""#, file.display())),
            )?;
            Ok("Opened the heat log.")
        }
        RowAction::Storage => {
            details::open(hwnd, "open", "ms-settings:storagesense", None)?;
            Ok("Opened Windows Storage settings.")
        }
        RowAction::DataFolder => {
            details::open(hwnd, "open", &data.to_string_lossy(), None)?;
            Ok("Opened the LotusPulse folder.")
        }
        _ => Ok(""),
    })();
    unsafe { feedback(hwnd, result) };
}

pub unsafe fn action_ready(hwnd: HWND) {
    let (result, quit) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let Some(ui) = s.as_mut() else {
            return (None, false);
        };
        let result = ui.action_reply.take().and_then(|rx| rx.try_recv().ok());
        (result, ui.quit_when_ready && !ui.connect.busy)
    });
    unsafe {
        if quit {
            DestroyWindow(hwnd);
        } else if let Some(result) = result {
            feedback(hwnd, result.map(|()| "Ollama unloaded the model."));
        }
    }
}

unsafe fn feedback(hwnd: HWND, result: Result<&str>) {
    let message = match result {
        Ok("") => return,
        Ok(message) => (true, message.to_owned()),
        Err(err) => (false, err.to_string()),
    };
    STATE.with(|s| {
        if let Some(ui) = s.borrow_mut().as_mut() {
            ui.list.feedback = Some(message);
            ui.list.hover = None;
            ui.list.focused = None;
        }
    });
    unsafe { refresh(hwnd) };
}

fn copy(hwnd: HWND, text: &str) -> Result<()> {
    const UNICODE_TEXT: u32 = 13;
    let data = wide(text);
    unsafe {
        if OpenClipboard(hwnd) == 0 {
            return Err("The clipboard is busy. Try again.".into());
        }
        let size = data.len() * size_of::<u16>();
        let memory = GlobalAlloc(GMEM_MOVEABLE, size);
        let ok = if memory.is_null() {
            false
        } else {
            let pointer = GlobalLock(memory).cast::<u16>();
            if pointer.is_null() {
                false
            } else {
                std::ptr::copy_nonoverlapping(data.as_ptr(), pointer, data.len());
                GlobalUnlock(memory);
                EmptyClipboard() != 0 && !SetClipboardData(UNICODE_TEXT, memory).is_null()
            }
        };
        CloseClipboard();
        if !ok {
            if !memory.is_null() {
                windows_sys::Win32::Foundation::GlobalFree(memory);
            }
            return Err("Windows could not copy the setup instructions.".into());
        }
    }
    Ok(())
}
