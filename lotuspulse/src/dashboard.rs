use super::{TrayState, health};
use lotuspulse_core::{monitor::Snapshot, wide};
use std::{collections::VecDeque, fmt::Write, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::*,
};

const WINDOW: u64 = 180;
const LABELS: [&str; 5] = [
    "GPU temperature",
    "GPU power",
    "CPU utility",
    "Memory commit",
    "VRAM",
];
const UNITS: [&str; 5] = [" °C", " W", "%", "%", " GiB"];

#[derive(Default)]
pub struct Chart {
    points: VecDeque<(u64, [Option<f64>; 5])>,
}
impl Chart {
    pub fn record(&mut self, s: &Snapshot) {
        let r = &s.reading;
        if r.sampled_at == 0 {
            return;
        }
        let gpu = r.gpu.as_ref();
        let point = (
            r.sampled_at,
            [
                gpu.and_then(|g| g.temp_c),
                gpu.and_then(|g| g.power_w),
                r.cpu_pct,
                r.commit_pct,
                gpu.and_then(|g| g.used_gb),
            ],
        );
        if self.points.capacity() == 0 {
            self.points.reserve_exact(WINDOW as usize + 1);
        }
        if self.points.back().is_some_and(|p| p.0 > point.0) {
            self.points.clear();
        }
        if self.points.back().is_some_and(|p| p.0 == point.0) {
            self.points.pop_back();
        }
        while self.points.front().is_some_and(|p| p.0 + WINDOW < point.0) {
            self.points.pop_front();
        }
        self.points.push_back(point);
    }
}

pub struct Palette {
    pub bg: u32,
    pub card: u32,
    pub line: u32,
    pub fg: u32,
    pub sub: u32,
    pub accent: u32,
    pub warm: u32,
    pub hot: u32,
    pub tint: u32,
}
fn rgb(hex: u32) -> u32 {
    ((hex & 255) << 16) | (hex & 0xff00) | (hex >> 16)
}
impl Palette {
    pub fn new(dark: bool) -> Self {
        let [bg, card, line, fg, sub, accent, warm, hot, tint] = if dark {
            [
                0x171b20, 0x20262c, 0x364047, 0xf2f6f7, 0xacb9bf, 0x73decc, 0xf4bb77, 0xff9285,
                0x263a3a,
            ]
        } else {
            [
                0xf0f4f4, 0xffffff, 0xd2dcdc, 0x142a2c, 0x496367, 0x096e68, 0x885100, 0xac392e,
                0xdbedeb,
            ]
        };
        Self {
            bg: rgb(bg),
            card: rgb(card),
            line: rgb(line),
            fg: rgb(fg),
            sub: rgb(sub),
            accent: rgb(accent),
            warm: rgb(warm),
            hot: rgb(hot),
            tint: rgb(tint),
        }
    }
}

pub struct Renderer {
    dc: HDC,
    bitmap: HBITMAP,
    original: HGDIOBJ,
    size: (i32, i32),
    fonts: [HFONT; 5],
    dpi: i32,
    pub chart: Chart,
    scratch: String,
    utf: Vec<u16>,
}
impl Renderer {
    pub fn new(dpi: i32) -> Self {
        let mut this = Self {
            dc: null_mut(),
            bitmap: null_mut(),
            original: null_mut(),
            size: (0, 0),
            fonts: [null_mut(); 5],
            dpi: 0,
            chart: Chart::default(),
            scratch: String::with_capacity(192),
            utf: Vec::with_capacity(200),
        };
        this.set_dpi(dpi);
        this
    }
    pub fn set_dpi(&mut self, dpi: i32) {
        if dpi == self.dpi {
            return;
        }
        self.dpi = dpi;
        for (font, (height, weight)) in
            self.fonts
                .iter_mut()
                .zip([(12, 600), (14, 400), (16, 600), (25, 600), (13, 400)])
        {
            unsafe {
                if !font.is_null() {
                    DeleteObject(*font);
                }
                *font = CreateFontW(
                    -height * dpi / 96,
                    0,
                    0,
                    0,
                    weight,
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
            }
        }
    }
    pub fn logical(&self, px: i32) -> i32 {
        px * 96 / self.dpi
    }
    fn px(&self, v: i32) -> i32 {
        v * self.dpi / 96
    }
    fn buffer(&mut self, target: HDC, size: (i32, i32)) -> bool {
        unsafe {
            if self.dc.is_null() {
                self.dc = CreateCompatibleDC(target);
            }
            if self.dc.is_null() {
                return false;
            }
            if self.size != size {
                let next = CreateCompatibleBitmap(target, size.0, size.1);
                if next.is_null() {
                    return false;
                }
                let prev = SelectObject(self.dc, next);
                if self.bitmap.is_null() {
                    self.original = prev;
                } else {
                    DeleteObject(self.bitmap);
                }
                self.bitmap = next;
                self.size = size;
            }
        }
        true
    }

    fn block(&self, x: i32, y: i32, w: i32, h: i32, color: u32, radius: i32) {
        unsafe {
            SelectObject(self.dc, GetStockObject(DC_BRUSH));
            SelectObject(self.dc, GetStockObject(NULL_PEN));
            SetDCBrushColor(self.dc, color);
            RoundRect(
                self.dc,
                self.px(x),
                self.px(y),
                self.px(x + w + 1),
                self.px(y + h + 1),
                self.px(radius),
                self.px(radius),
            );
        }
    }
    fn label(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        font: usize,
        color: u32,
        value: &str,
        right: bool,
    ) {
        self.utf.clear();
        self.utf.extend(value.encode_utf16());
        let mut r = RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(x + w),
            bottom: self.px(y + h),
        };
        unsafe {
            SelectObject(self.dc, self.fonts[font]);
            SetTextColor(self.dc, color);
            DrawTextW(
                self.dc,
                self.utf.as_ptr(),
                self.utf.len() as i32,
                &mut r,
                DT_SINGLELINE
                    | DT_VCENTER
                    | DT_NOPREFIX
                    | DT_END_ELLIPSIS
                    | if right { DT_RIGHT } else { 0 },
            );
        }
    }
    fn formatted(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        font: usize,
        c: u32,
        args: std::fmt::Arguments,
        right: bool,
    ) {
        let mut buf = std::mem::take(&mut self.scratch);
        buf.clear();
        let _ = buf.write_fmt(args);
        self.label(x, y, w, h, font, c, &buf, right);
        self.scratch = buf;
    }
    fn spark(&self, index: usize, x: i32, y: i32, w: i32, h: i32, color: u32, line: u32) {
        self.block(x, y + h, w, 1, line, 0);
        let Some((now, _)) = self.chart.points.back() else {
            return;
        };
        let mut low = f64::INFINITY;
        let mut high = f64::NEG_INFINITY;
        for (_, v) in &self.chart.points {
            if let Some(n) = v[index] {
                low = low.min(n);
                high = high.max(n);
            }
        }
        let pad = ([1.0, 2.0, 2.0, 0.5, 0.15][index] as f64).max((high - low) * 0.12);
        let (low, high) = (low - pad, high + pad);
        let mut prev = None;
        unsafe {
            SelectObject(self.dc, GetStockObject(DC_PEN));
            SetDCPenColor(self.dc, color);
            for (t, v) in &self.chart.points {
                let Some(n) = v[index] else {
                    prev = None;
                    continue;
                };
                let at = POINT {
                    x: self.px(x + w - (now.saturating_sub(*t) as i32 * w / WINDOW as i32)),
                    y: self.px(y + h - ((n - low) / (high - low) * h as f64).round() as i32),
                };
                match prev {
                    Some(last) if t.saturating_sub(last) <= 12 => {
                        LineTo(self.dc, at.x, at.y);
                    }
                    _ => {
                        SetPixelV(self.dc, at.x, at.y, color);
                    }
                }
                MoveToEx(self.dc, at.x, at.y, null_mut());
                prev = Some(*t);
            }
        }
    }

    pub fn paint(&mut self, to: HDC, size: (i32, i32), p: &Palette, s: &Snapshot, detail: bool) {
        if size.0 <= 0 || size.1 <= 0 || !self.buffer(to, size) {
            return;
        }
        let w = self.logical(size.0);
        let h = self.logical(size.1);
        let saved = unsafe { SaveDC(self.dc) };
        unsafe {
            SetBkMode(self.dc, TRANSPARENT as i32);
        }
        self.block(0, 0, w + 2, h + 2, p.bg, 0);
        self.label(22, 10, w - 230, 30, 2, p.fg, "LotusPulse", false);
        self.label(
            w - 246,
            10,
            224,
            30,
            4,
            p.sub,
            s.reading
                .gpu
                .as_ref()
                .and_then(|g| g.name.as_deref())
                .unwrap_or("Hardware monitor"),
            true,
        );
        if !detail {
            let state = health(s);
            let (label, description, color) = match state {
                TrayState::Ready => (
                    "Calm",
                    "Headroom is available for another workload.",
                    p.accent,
                ),
                TrayState::Busy => (
                    "Busy",
                    "Resources are in use. Check active budgets before starting work.",
                    p.warm,
                ),
                TrayState::Hot => (
                    "Hot",
                    "GPU temperature has reached the heat threshold.",
                    p.hot,
                ),
                TrayState::Pressure => (
                    "Memory pressure",
                    if s.pressure
                        .contains(&lotuspulse_core::history::Cause::CommitPressure)
                    {
                        "Committed memory has reached its budget limit."
                    } else {
                        "Available memory has reached a configured limit."
                    },
                    p.hot,
                ),
                TrayState::Warning => (
                    "Low disk space",
                    "Free space on the system volume is below its limit.",
                    p.warm,
                ),
                TrayState::Unknown => (
                    "Awaiting sensors",
                    s.notice
                        .as_deref()
                        .unwrap_or("Waiting for current hardware readings."),
                    p.sub,
                ),
            };
            self.block(18, 48, w - 36, 75, p.card, 14);
            self.block(18, 62, 3, 45, color, 3);
            self.label(34, 54, w - 68, 34, 3, color, label, false);
            self.label(34, 87, w - 68, 25, 1, p.fg, description, false);
            self.label(22, 134, w - 200, 24, 2, p.fg, "Live sensors", false);
            self.label(w - 186, 134, 164, 24, 4, p.sub, "Last 3 minutes", true);
            let latest = self.chart.points.back().map(|p| p.1).unwrap_or_default();
            let row = ((h - 373) / 5).clamp(30, 53);
            self.block(18, 166, w - 36, row * 5, p.card, 14);
            for i in 0..5 {
                let y = 166 + row * i as i32;
                let color = match i {
                    0 | 1 => p.warm,
                    3 if state == TrayState::Pressure => p.hot,
                    _ => p.accent,
                };
                self.label(32, y, 126, row, 1, p.fg, LABELS[i], false);
                self.spark(i, 164, y + 10, (w - 310).max(25), row - 22, color, p.line);
                if let Some(n) = latest[i] {
                    self.formatted(
                        w - 136,
                        y,
                        101,
                        row,
                        2,
                        p.fg,
                        format_args!("{:.*}{}", usize::from(i == 4), n, UNITS[i]),
                        true,
                    );
                } else {
                    self.label(w - 136, y, 101, row, 2, p.sub, "—", true);
                }
                if i < 4 {
                    self.block(32, y + row - 1, w - 64, 1, p.line, 0);
                }
            }
            let y = 178 + row * 5;
            self.label(22, y, 150, 24, 2, p.fg, "Workloads", false);
            self.label(
                w - 250,
                y,
                228,
                24,
                4,
                p.sub,
                match &s.keep_awake {
                    Some(k) if k.error.is_some() => "Keep awake unavailable",
                    Some(k) if k.active => "Keep awake on",
                    Some(_) => "Keep awake idle",
                    None => "Keep awake pending",
                },
                true,
            );
            let col = (w - 46) / 2;
            self.block(18, y + 32, col, 68, p.card, 12);
            self.block(28 + col, y + 32, col, 68, p.card, 12);
            self.formatted(
                30,
                y + 37,
                col - 24,
                24,
                2,
                p.fg,
                format_args!("{} budget holds", s.holders.len()),
                false,
            );
            self.label(
                30,
                y + 62,
                col - 24,
                25,
                4,
                p.sub,
                s.holders
                    .first()
                    .map(|h| h.agent.as_str())
                    .unwrap_or("No active reservations"),
                false,
            );
            self.formatted(
                40 + col,
                y + 37,
                col - 24,
                24,
                2,
                p.fg,
                format_args!("{} model signals", s.models.len()),
                false,
            );
            if let Some(model) = s.models.first() {
                if let Some(gb) = model.vram_gb {
                    self.formatted(
                        40 + col,
                        y + 62,
                        col - 24,
                        25,
                        4,
                        p.sub,
                        format_args!("{} · {gb:.1} GiB", model.name),
                        false,
                    );
                } else {
                    self.label(40 + col, y + 62, col - 24, 25, 4, p.sub, &model.name, false);
                }
            } else {
                self.label(
                    40 + col,
                    y + 62,
                    col - 24,
                    25,
                    4,
                    p.sub,
                    "None detected",
                    false,
                );
            }
            if y + 128 <= h - 46 {
                let cpu = &s.reading;
                if let Some(t) = cpu.cpu_temp_c {
                    self.formatted(
                        22,
                        y + 108,
                        w - 44,
                        22,
                        4,
                        p.sub,
                        format_args!("CPU package   {t:.1} °C"),
                        false,
                    );
                } else {
                    self.formatted(
                        22,
                        y + 108,
                        w - 44,
                        22,
                        4,
                        p.sub,
                        format_args!(
                            "CPU proxy   {}   ·   {}",
                            cpu.cpu_stress.as_deref().unwrap_or("Pending"),
                            cpu.power_plan
                                .as_deref()
                                .unwrap_or("Power plan unavailable")
                        ),
                        false,
                    );
                }
            }
        }
        self.block(0, h - 46, w, 46, p.card, 0);
        self.block(0, h - 46, w, 1, p.line, 0);
        for (i, title) in ["Overview", "Details", "Settings…"].iter().enumerate() {
            let col = w / 3;
            let active = (i == 0 && !detail) || (i == 1 && detail);
            if active {
                self.block(i as i32 * col + 8, h - 39, col - 16, 32, p.tint, 10);
            }
            self.label(
                i as i32 * col + 20,
                h - 39,
                col - 40,
                32,
                if active { 0 } else { 1 },
                if active { p.accent } else { p.fg },
                title,
                false,
            );
        }
        unsafe {
            BitBlt(to, 0, 0, size.0, size.1, self.dc, 0, 0, SRCCOPY);
            RestoreDC(self.dc, saved);
        }
    }
}
impl Drop for Renderer {
    fn drop(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                SelectObject(self.dc, self.original);
                DeleteDC(self.dc);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            for f in self.fonts {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_keeps_three_minutes_and_replaces_duplicate_seconds() {
        let mut chart = Chart::default();
        let mut snapshot = Snapshot::default();
        for t in 1..=240 {
            snapshot.reading.sampled_at = t;
            chart.record(&snapshot);
        }
        assert_eq!(chart.points.front().unwrap().0, 60);
        snapshot.reading.cpu_pct = Some(33.0);
        chart.record(&snapshot);
        assert_eq!(chart.points.len(), 181);
        assert_eq!(chart.points.back().unwrap().1[2], Some(33.0));
        snapshot.reading.sampled_at = 5;
        chart.record(&snapshot);
        assert_eq!(chart.points.len(), 1);
    }
}
