use crate::{
    FLEET_UPDATE, Panel, STATE,
    dashboard::{Bounds, Renderer},
    palette::Palette,
    panels::{Line, List},
};
use lotuspulse_core::{
    fleet::{FleetReader, FleetSnapshot, Summary},
    history,
    monitor::Snapshot,
};
use std::{path::Path, ptr::null};
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::InvalidateRect,
    UI::WindowsAndMessaging::{IsIconic, IsWindowVisible, PostMessageW},
};

#[derive(Default)]
pub struct View {
    reader: Option<FleetReader>,
    result: Option<lotuspulse_core::Result<FleetSnapshot>>,
    local: Option<(u64, Summary)>,
}

impl View {
    pub fn hide(&mut self) {
        self.reader = None;
        self.result = None;
    }

    pub fn visible(&mut self, hwnd: HWND, data: &Path, visible: bool) {
        if !visible {
            self.hide();
        } else if self.reader.is_none() {
            let window = hwnd as usize;
            match FleetReader::start(data.to_owned(), move || unsafe {
                PostMessageW(window as HWND, FLEET_UPDATE, 0, 0);
            }) {
                Ok(reader) => self.reader = Some(reader),
                Err(e) => self.result = Some(Err(e)),
            }
        }
    }

    pub fn local_sample(&mut self, snapshot: &Snapshot) {
        let at = snapshot.reading.sampled_at;
        if at != 0
            && self
                .local
                .as_ref()
                .is_none_or(|(previous, _)| *previous != at)
        {
            self.local = Some((
                at,
                Summary::from_reading(&snapshot.reading, snapshot.holders.iter().map(|h| h.kind)),
            ));
        }
    }

    pub fn lines(&self, hot_at: f64) -> Vec<Line> {
        let local = self
            .local
            .as_ref()
            .filter(|(at, _)| history::age(*at) <= 12)
            .map(|(_, s)| s);
        let mut cards = vec![("This machine", local)];
        let notice = match &self.result {
            Some(Ok(snapshot)) => {
                let fresh = snapshot.fresh();
                cards.extend(
                    snapshot
                        .peers
                        .iter()
                        .map(|p| (p.name.as_str(), p.summary.as_ref().filter(|_| fresh))),
                );
                snapshot.peers.is_empty().then_some((
                    "No peers configured",
                    "See Pulse Fleet in the README to add a peer.",
                ))
            }
            Some(Err(_)) => Some((
                "Fleet configuration unavailable",
                "Check fleet.json and its permissions.",
            )),
            None => Some(("Checking Fleet…", "")),
        };
        lines(&cards, notice, hot_at)
    }
}

pub fn open(hwnd: HWND) {
    STATE.with_borrow_mut(|state| {
        if let Some(ui) = state {
            if ui.panel != Panel::Fleet {
                ui.panel = Panel::Fleet;
                ui.list = List::default();
                ui.monitor.panel(None);
            }
            ui.fleet.local_sample(&ui.snapshot);
            ui.fleet.visible(hwnd, &ui.data, unsafe {
                IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0
            });
        }
    });
    unsafe {
        InvalidateRect(hwnd, null(), 0);
    }
}

pub fn updated(hwnd: HWND) {
    let changed = STATE.with_borrow_mut(|state| {
        let Some(view) = state
            .as_mut()
            .and_then(|ui| (ui.panel == Panel::Fleet).then_some(&mut ui.fleet))
        else {
            return false;
        };
        if let Some(result) = view
            .reader
            .as_ref()
            .and_then(|r| r.updates.try_iter().last())
        {
            view.result = Some(result);
            return true;
        }
        false
    });
    if changed {
        unsafe {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

pub enum Row {
    Machine {
        status: String,
        readings: Vec<String>,
    },
    Room {
        fraction: f64,
        vram: bool,
    },
}

impl Row {
    pub fn height(&self) -> i32 {
        match self {
            Self::Machine { readings, .. } => 36 + readings.len() as i32 * 18,
            Self::Room { .. } => 54,
        }
    }

    pub fn paint(&self, r: &mut Renderer, b: Bounds, p: &Palette, line: &Line, radius: i32) {
        let (x, y, w) = (b.x, b.y, b.w);
        match self {
            Self::Machine { status, readings } => {
                let measured = r.text_width(4, status);
                let status_w = (r.logical(measured) + 3).min(2 * w / 3);
                let color = match line.tone {
                    crate::panels::Tone::Error => p.hot,
                    crate::panels::Tone::Good => p.accent,
                    _ => p.sub,
                };
                r.block(x, y + 13, 6, 6, color, radius);
                r.label(
                    x + 12,
                    y + 3,
                    w - status_w - 15,
                    26,
                    2,
                    p.fg,
                    &line.title,
                    false,
                );
                r.label(
                    x + w - status_w,
                    y + 3,
                    status_w,
                    26,
                    4,
                    color,
                    status,
                    true,
                );
                for (i, reading) in readings.iter().enumerate() {
                    r.label(x, y + 29 + i as i32 * 18, w, 18, 4, p.sub, reading, false);
                }
            }
            Self::Room { fraction, vram } => {
                r.label(x, y + 2, w, 20, 2, p.fg, &line.title, false);
                r.label(x, y + 22, w, 18, 4, p.sub, &line.detail, false);
                r.block(x, y + 43, w, 4, p.line, radius);
                let fill = (f64::from(w) * fraction).round() as i32;
                if fill > 0 {
                    r.block(
                        x,
                        y + 43,
                        fill,
                        4,
                        if *vram { p.accent } else { p.sub },
                        radius,
                    );
                }
            }
        }
    }
}

fn value(n: Option<f64>, digits: usize, unit: &str) -> String {
    n.map_or_else(|| "—".into(), |v| format!("{v:.digits$}{unit}"))
}

fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn metrics(s: &Summary) -> String {
    let cpu = match (s.load_1m, s.cpu_busy_pct) {
        (Some(load), _) => format!("1-min load {load:.2}"),
        (None, Some(busy)) => format!("CPU busy {busy:.0}%"),
        _ => "1-min load —".into(),
    };
    format!(
        "{} · disk {} · {cpu}",
        count(s.slot_count, "slot"),
        value(s.disk_pct, 0, "%")
    )
}

fn machine(name: &str, summary: Option<&Summary>, local: bool, hot_at: f64) -> Line {
    let mut readings = Vec::new();
    let status = if let Some(s) = summary {
        readings.push(metrics(s));
        if let Some(gpu) = s.gpu_temp_c {
            // Only this PC is known to have a discrete GPU; a peer's may be integrated (a Mac's is).
            let label = if local { "dGPU" } else { "GPU" };
            readings.push(format!("{label} {gpu:.0} °C"));
        }
        let categories: Vec<_> = [
            (s.slot_categories.gpu_model, "GPU model"),
            (s.slot_categories.heavy_build, "heavy build"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, label)| count(n, label))
        .collect();
        if !categories.is_empty() {
            readings.push(categories.join(" · "));
        }
        s.cpu_temp_c.map_or_else(
            || "Temperature unknown".into(),
            |v| format!("CPU {v:.0} °C"),
        )
    } else if local {
        "Waiting for sample".into()
    } else {
        "Not reachable".into()
    };
    Line {
        tone: match summary.and_then(|s| s.cpu_temp_c) {
            Some(v) if v >= hot_at => crate::panels::Tone::Error,
            Some(_) => crate::panels::Tone::Good,
            None => crate::panels::Tone::Muted,
        },
        fleet: Some(Row::Machine { status, readings }),
        ..Line::new(name, "")
    }
}

fn room(s: &Summary) -> f64 {
    s.free_vram_gb.or(s.free_ram_gb).unwrap_or_default()
}

fn lines(
    cards: &[(&str, Option<&Summary>)],
    notice: Option<(&str, &str)>,
    hot_at: f64,
) -> Vec<Line> {
    let mut lines: Vec<_> = cards
        .iter()
        .enumerate()
        .map(|(i, (name, s))| machine(name, *s, i == 0, hot_at))
        .collect();
    if let Some((title, detail)) = notice {
        lines.push(Line::new(title, detail));
    }
    let live: Vec<_> = cards
        .iter()
        .filter_map(|(name, s)| Some((*name, (*s)?)))
        .collect();
    let max = live.iter().map(|(_, s)| room(s)).fold(0.0, f64::max);
    if !live.is_empty() {
        lines.push(Line::section("Room for the next job"));
    }
    for (name, s) in live {
        let fraction = if max > 0.0 { room(s) / max } else { 0.0 };
        let detail = format!(
            "RAM {} · VRAM {}",
            value(s.free_ram_gb, 1, " GiB free"),
            value(s.free_vram_gb, 1, " GiB free")
        );
        lines.push(Line {
            fleet: Some(Row::Room {
                fraction,
                vram: s.free_vram_gb.is_some(),
            }),
            ..Line::new(name, detail)
        });
    }
    lines
}

#[cfg(test)]
mod tests;
