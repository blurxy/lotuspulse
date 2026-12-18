use crate::{
    Panel,
    palette::Palette,
    panels::{Action, FOOTER, List, TOP, Tone},
    skins::Skin,
    tray::{IconColors, Icons, TrayState, health},
};
use lotuspulse_core::{Config, SkinId, history::Cause, monitor::Snapshot, wide};
use std::{fmt::Write, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{POINT, RECT, SIZE},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx},
};

#[derive(Clone, Copy)]
pub struct Bounds {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Bounds {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn inset(self, d: i32) -> Self {
        Self::new(self.x + d, self.y + d, self.w - 2 * d, self.h - 2 * d)
    }
}

// Keep the dashboard within reading distance on a wide monitor. Each face
// has different fixed instruments above its flexible tiles or ledger.
fn overview_bounds(w: i32, h: i32, skin: SkinId) -> Bounds {
    let (margin, top, max_height) = match skin {
        SkinId::FluentSovereign => (4, 5, if w < 449 { 432 } else { 600 }),
        SkinId::LotusInInk => (16, 10, 520),
        SkinId::PhosphorLedger => (16, 10, 464),
        SkinId::NeedleAndLamp => (16, 10, 524),
    };
    let width = (w - 2 * margin).min(800);
    Bounds::new((w - width) / 2, top, width, (h - 46 - top).min(max_height))
}

pub struct Reading {
    pub label: &'static str,
    pub value: Option<f64>,
    pub limit: Option<f64>,
    pub unit: &'static str,
    pub lower_limit: bool,
}

impl Reading {
    fn new(
        label: &'static str,
        value: Option<f64>,
        limit: Option<f64>,
        unit: &'static str,
    ) -> Self {
        Self {
            label,
            value: value.filter(|n| n.is_finite()),
            limit,
            unit,
            lower_limit: false,
        }
    }

    pub fn fraction(&self) -> Option<f64> {
        let (n, limit) = self.value.zip(self.limit)?;
        if limit <= 0. {
            return None;
        }
        Some(if self.lower_limit {
            limit / n.max(limit)
        } else {
            n / limit
        })
    }

    pub fn tint(&self, p: &Palette) -> u32 {
        match self.value.zip(self.limit) {
            Some((n, limit))
                if (self.lower_limit && n <= limit) || (!self.lower_limit && n >= limit) =>
            {
                p.hot
            }
            _ => p.accent,
        }
    }

    fn digits(&self) -> usize {
        usize::from(self.unit == " GiB")
    }
}

pub struct Overview<'a> {
    pub state: TrayState,
    pub headline: String,
    pub secondary: String,
    pub readings: [Reading; 6],
    pub snapshot: &'a Snapshot,
}

impl<'a> Overview<'a> {
    fn new(snapshot: &'a Snapshot, config: &Config) -> Self {
        let r = &snapshot.reading;
        let gpu = r.gpu.as_ref();
        let state = health(snapshot);
        let mut readings = [
            Reading::new(
                "CPU temperature",
                r.cpu_temp_c,
                Some(config.cpu_heat_c),
                " °C",
            ),
            Reading::new(
                "GPU temperature",
                gpu.and_then(|g| g.temp_c),
                Some(config.gpu_heat_c),
                " °C",
            ),
            Reading::new("CPU utility", r.cpu_pct, Some(config.limits.cpu_pct), "%"),
            Reading::new(
                "Memory commit",
                r.commit_pct,
                Some(config.limits.commit_pct),
                "%",
            ),
            Reading::new(
                "VRAM",
                gpu.and_then(|g| g.used_gb),
                gpu.and_then(|g| g.total_gb)
                    .map(|gb| gb * config.limits.vram_pct / 100.),
                " GiB",
            ),
            Reading::new(
                "Available RAM",
                r.available_gb,
                Some(config.limits.free_ram_gb),
                " GiB",
            ),
        ];
        readings[5].lower_limit = true;
        let (headline, secondary) = match state {
            TrayState::Held if let Some(h) = snapshot.holders.first() => (
                format!("{} · {}", h.agent, h.reason),
                format!(
                    "Held for {} · {} remaining",
                    duration(snapshot.reading.sampled_at.saturating_sub(h.claimed_at)),
                    duration(h.expires_at.saturating_sub(snapshot.reading.sampled_at))
                ),
            ),
            TrayState::CpuHot | TrayState::GpuHot | TrayState::BothHot => (
                state.tip(snapshot),
                if state == TrayState::BothHot {
                    format!(
                        "CPU limit {:.0} °C · GPU limit {:.0} °C",
                        config.cpu_heat_c, config.gpu_heat_c
                    )
                } else {
                    format!(
                        "Thermal limit {:.0} °C",
                        if state == TrayState::CpuHot {
                            config.cpu_heat_c
                        } else {
                            config.gpu_heat_c
                        }
                    )
                },
            ),
            TrayState::Pressure => (
                snapshot
                    .pressure
                    .first()
                    .map_or(state.label(), |cause| cause.label())
                    .into(),
                match snapshot.pressure.first() {
                    Some(Cause::VramPressure) => {
                        format!("VRAM limit {:.0}%", config.limits.vram_pct)
                    }
                    Some(Cause::LowRam) => format!(
                        "Keep at least {:.1} GiB available.",
                        config.limits.free_ram_gb
                    ),
                    _ => format!("Memory commit limit {:.0}%", config.limits.commit_pct),
                },
            ),
            TrayState::Warning => (
                r.disk_free_gb.map_or_else(
                    || "System volume".into(),
                    |gb| format!("{} · {gb:.1} GiB free", r.disk_volume),
                ),
                format!("Free space limit {:.1} GiB", config.low_disk_gb),
            ),
            TrayState::Unknown => (
                snapshot.notice.clone().unwrap_or_else(|| {
                    if r.sampled_at != 0 && r.cpu_temp_c.is_none() {
                        "CPU temperature unavailable".into()
                    } else {
                        "Waiting for hardware readings".into()
                    }
                }),
                r.cpu_temp_error.clone().unwrap_or_default(),
            ),
            TrayState::Busy => (
                "Hardware is in use".into(),
                "Check active workloads before starting a heavy job.".into(),
            ),
            _ => ("Machine ready".into(), "No active resource holds.".into()),
        };
        Self {
            state,
            headline,
            secondary,
            readings,
            snapshot,
        }
    }

    pub fn keep_awake_label(&self) -> &'static str {
        match &self.snapshot.keep_awake {
            Some(k) if k.error.is_some() => "Unavailable",
            Some(k) if k.active => "On",
            Some(_) => "Idle",
            None => "Pending",
        }
    }

    pub fn state_color(&self, p: &Palette) -> u32 {
        match self.state.shape() {
            TrayState::CpuHot => p.hot,
            TrayState::Busy | TrayState::Pressure | TrayState::Warning => p.warm,
            TrayState::Unknown => p.sub,
            _ => p.accent,
        }
    }
}

fn duration(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds} s")
    } else {
        format!("{} min", seconds / 60)
    }
}

struct Artwork {
    dc: HDC,
    bitmap: HBITMAP,
    original: HGDIOBJ,
}

impl Drop for Artwork {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.original);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub struct Renderer {
    dc: HDC,
    bitmap: HBITMAP,
    original: HGDIOBJ,
    size: (i32, i32),
    fonts: [HFONT; 7],
    skin: &'static Skin,
    glyphs: Icons,
    artwork: std::collections::HashMap<(u64, i32, i32), Artwork>,
    dpi: i32,
    scratch: String,
    utf: Vec<u16>,
}
impl Renderer {
    pub fn new(dpi: i32, skin: &'static Skin) -> Self {
        let mut this = Self {
            dc: null_mut(),
            bitmap: null_mut(),
            original: null_mut(),
            size: (0, 0),
            fonts: [null_mut(); 7],
            skin,
            glyphs: Icons::default(),
            artwork: Default::default(),
            dpi: 0,
            scratch: String::with_capacity(192),
            utf: Vec::with_capacity(200),
        };
        this.set_dpi(dpi);
        this
    }
    pub fn set_dpi(&mut self, dpi: i32) {
        self.appearance(dpi, self.skin);
    }
    pub fn appearance(&mut self, dpi: i32, skin: &'static Skin) {
        if dpi == self.dpi && std::ptr::eq(skin, self.skin) {
            return;
        }
        self.clear_artwork();
        self.dpi = dpi;
        self.skin = skin;
        for (font, crate::skins::Font(face, height, weight)) in
            self.fonts.iter_mut().zip(skin.fonts)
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
                    wide(face).as_ptr(),
                );
            }
        }
    }
    pub fn logical(&self, px: i32) -> i32 {
        px * 96 / self.dpi
    }
    pub fn px(&self, v: i32) -> i32 {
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

    pub fn block(&self, x: i32, y: i32, w: i32, h: i32, color: u32, radius: i32) {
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
    #[allow(clippy::too_many_arguments)]
    pub fn label(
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
        self.text(
            Bounds::new(x, y, w, h),
            font,
            color,
            value,
            if right { DT_RIGHT } else { DT_LEFT },
        );
    }
    fn text(&mut self, b: Bounds, font: usize, color: u32, value: &str, align: u32) {
        self.utf.clear();
        self.utf.extend(value.encode_utf16());
        let mut r = RECT {
            left: self.px(b.x),
            top: self.px(b.y),
            right: self.px(b.x + b.w),
            bottom: self.px(b.y + b.h),
        };
        unsafe {
            SelectObject(self.dc, self.fonts[font]);
            SetTextColor(self.dc, color);
            DrawTextW(
                self.dc,
                self.utf.as_ptr(),
                self.utf.len() as i32,
                &mut r,
                DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS | align,
            );
        }
    }
    /// Measures the selected GDI font in device pixels.
    pub fn text_width(&mut self, font: usize, text: &str) -> i32 {
        self.utf.clear();
        self.utf.extend(text.encode_utf16());
        let mut size = SIZE::default();
        unsafe {
            SelectObject(self.dc, self.fonts[font]);
            GetTextExtentPoint32W(self.dc, self.utf.as_ptr(), self.utf.len() as i32, &mut size);
        }
        size.cx
    }

    #[allow(clippy::too_many_arguments)]
    pub fn formatted(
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
    pub fn polygon(&self, x: i32, y: i32, points: &[(i32, i32)], color: u32) {
        let mut vertices = [POINT::default(); 24];
        for (point, &(dx, dy)) in vertices.iter_mut().zip(points) {
            *point = POINT {
                x: self.px(x + dx),
                y: self.px(y + dy),
            };
        }
        unsafe {
            SelectObject(self.dc, GetStockObject(DC_BRUSH));
            SelectObject(self.dc, GetStockObject(NULL_PEN));
            SetDCBrushColor(self.dc, color);
            Polygon(self.dc, vertices.as_ptr(), points.len() as i32);
        }
    }

    pub fn ellipse(&self, b: Bounds, color: u32) {
        unsafe {
            SelectObject(self.dc, GetStockObject(DC_BRUSH));
            SelectObject(self.dc, GetStockObject(NULL_PEN));
            SetDCBrushColor(self.dc, color);
            Ellipse(
                self.dc,
                self.px(b.x),
                self.px(b.y),
                self.px(b.x + b.w),
                self.px(b.y + b.h),
            );
        }
    }

    pub fn stroke(&self, x: i32, y: i32, points: &[(i32, i32)], color: u32) {
        let mut vertices = [POINT::default(); 32];
        assert!(points.len() <= vertices.len());
        for (point, &(dx, dy)) in vertices.iter_mut().zip(points) {
            *point = POINT {
                x: self.px(x + dx),
                y: self.px(y + dy),
            };
        }
        unsafe {
            SelectObject(self.dc, GetStockObject(DC_PEN));
            SetDCPenColor(self.dc, color);
            Polyline(self.dc, vertices.as_ptr(), points.len() as i32);
        }
    }

    /// Upload a packed, bottom-up 24-bit BMP into an artwork cache surface.
    pub fn draw_bmp24(&self, b: Bounds, side: i32, bmp: &[u8]) {
        // These square, four-pixel-aligned assets have a 14-byte file header
        // and a 40-byte BITMAPINFOHEADER, with no palette or row padding.
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: side,
                biHeight: side,
                biPlanes: 1,
                biBitCount: 24,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let pixels = &bmp[54..];
        assert_eq!(pixels.len(), (side * side * 3) as usize);
        unsafe {
            let saved = SaveDC(self.dc);
            SetStretchBltMode(self.dc, HALFTONE);
            SetBrushOrgEx(self.dc, 0, 0, null_mut());
            StretchDIBits(
                self.dc,
                self.px(b.x),
                self.px(b.y),
                self.px(b.w),
                self.px(b.h),
                0,
                0,
                side,
                side,
                pixels.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
            RestoreDC(self.dc, saved);
        }
    }

    pub fn clear_artwork(&mut self) {
        self.artwork.clear();
    }

    pub fn artwork(
        &mut self,
        b: Bounds,
        tag: u64,
        supersample: bool,
        draw: impl FnOnce(&mut Self, Bounds),
    ) {
        let (w, h) = (self.px(b.w), self.px(b.h));
        let key = (tag, w, h);
        let scale = if supersample { 2 } else { 1 };
        if !self.artwork.contains_key(&key) {
            let Some(surface) = (unsafe {
                let dc = CreateCompatibleDC(self.dc);
                let bitmap = CreateCompatibleBitmap(self.dc, w * scale, h * scale);
                if dc.is_null() || bitmap.is_null() {
                    if !dc.is_null() {
                        DeleteDC(dc);
                    }
                    if !bitmap.is_null() {
                        DeleteObject(bitmap);
                    }
                    None
                } else {
                    Some(Artwork {
                        dc,
                        bitmap,
                        original: SelectObject(dc, bitmap),
                    })
                }
            }) else {
                draw(self, b);
                return;
            };
            let output = std::mem::replace(&mut self.dc, surface.dc);
            self.dpi *= scale;
            unsafe {
                SetBkMode(self.dc, TRANSPARENT as i32);
            }
            draw(self, Bounds::new(0, 0, b.w, b.h));
            self.dpi /= scale;
            self.dc = output;
            if self.artwork.len() >= 12 {
                self.artwork.clear();
            }
            self.artwork.insert(key, surface);
        }
        let source = self.artwork[&key].dc;
        unsafe {
            if supersample {
                let saved = SaveDC(self.dc);
                SetStretchBltMode(self.dc, HALFTONE);
                SetBrushOrgEx(self.dc, 0, 0, null_mut());
                StretchBlt(
                    self.dc,
                    self.px(b.x),
                    self.px(b.y),
                    w,
                    h,
                    source,
                    0,
                    0,
                    w * scale,
                    h * scale,
                    SRCCOPY,
                );
                RestoreDC(self.dc, saved);
            } else {
                BitBlt(
                    self.dc,
                    self.px(b.x),
                    self.px(b.y),
                    w,
                    h,
                    source,
                    0,
                    0,
                    SRCCOPY,
                );
            }
        }
    }

    pub fn glyph(&mut self, b: Bounds, state: TrayState, colors: IconColors) {
        let size = self.px(b.w).max(self.px(b.h)) as u32;
        let icon = self.glyphs.get(self.skin, state, size, colors);
        unsafe {
            DrawIconEx(
                self.dc,
                self.px(b.x),
                self.px(b.y),
                icon,
                self.px(b.w),
                self.px(b.h),
                0,
                null_mut(),
                DI_NORMAL,
            );
        }
    }

    pub fn meter(&self, b: Bounds, p: &Palette, m: &Reading, radius: i32) {
        self.block(b.x, b.y, b.w, b.h, p.line, radius);
        if let Some(n) = m.fraction() {
            let fill = (b.w as f64 * n.clamp(0., 1.)).round() as i32;
            if fill > 0 {
                self.block(b.x, b.y, fill, b.h, m.tint(p), radius);
            }
        }
    }

    pub fn value(&mut self, b: Bounds, p: &Palette, m: &Reading, font: usize, right: bool) {
        if let Some(n) = m.value {
            self.formatted(
                b.x,
                b.y,
                b.w,
                b.h,
                font,
                p.fg,
                format_args!("{:.*}{}", m.digits(), n, m.unit),
                right,
            );
        } else {
            self.label(b.x, b.y, b.w, b.h, font, p.sub, "—", right);
        }
    }

    /// Fluent tiles set the numeric value and its smaller unit on a shared baseline.
    pub fn display_value(&mut self, b: Bounds, p: &Palette, reading: &Reading) {
        let Some(value) = reading.value else {
            self.value(b, p, reading, 5, false);
            return;
        };
        let mut number = std::mem::take(&mut self.scratch);
        number.clear();
        let _ = write!(number, "{:.*}", reading.digits(), value);
        let unit = reading.unit.trim_start();
        let unit_width = self.text_width(2, unit);
        let number_width = self.text_width(5, &number);
        let gap = self.px(3);
        if number_width + gap + unit_width > self.px(b.w) {
            self.scratch = number;
            self.value(b, p, reading, 2, false);
            return;
        }
        let clip = RECT {
            left: self.px(b.x),
            top: self.px(b.y),
            right: self.px(b.x + b.w),
            bottom: self.px(b.y + b.h),
        };
        unsafe {
            SelectObject(self.dc, self.fonts[5]);
            let mut metrics = TEXTMETRICW::default();
            GetTextMetricsW(self.dc, &mut metrics);
            let baseline =
                clip.top + (clip.bottom - clip.top - metrics.tmHeight) / 2 + metrics.tmAscent;
            let previous = SetTextAlign(self.dc, TA_LEFT | TA_BASELINE);
            SetTextColor(self.dc, p.fg);
            for (font, x, text) in [
                (5, clip.left, number.as_str()),
                (2, clip.left + number_width + gap, unit),
            ] {
                self.utf.clear();
                self.utf.extend(text.encode_utf16());
                SelectObject(self.dc, self.fonts[font]);
                ExtTextOutW(
                    self.dc,
                    x,
                    baseline,
                    ETO_CLIPPED,
                    &clip,
                    self.utf.as_ptr(),
                    self.utf.len() as u32,
                    std::ptr::null(),
                );
            }
            SetTextAlign(self.dc, previous);
        }
        self.scratch = number;
    }

    pub fn limit(&mut self, b: Bounds, p: &Palette, m: &Reading, right: bool) {
        if let Some(limit) = m.limit {
            let label = if m.lower_limit { "Floor" } else { "Limit" };
            self.formatted(
                b.x,
                b.y,
                b.w,
                b.h,
                4,
                p.sub,
                format_args!("{label} {:.*}{}", m.digits(), limit, m.unit),
                right,
            );
        }
    }

    pub fn ledger(
        &mut self,
        b: Bounds,
        p: &Palette,
        entries: &[Reading],
        height: i32,
        radius: i32,
        font: usize,
    ) {
        let label_pixels = entries
            .iter()
            .map(|m| self.text_width(font, m.label))
            .max()
            .unwrap_or(0);
        let label_w = (self.logical(label_pixels) + 8).min(b.w / 2);
        let value_w = b.w / 4;
        for (idx, m) in entries.iter().enumerate() {
            let y = b.y + idx as i32 * height;
            self.block(b.x, y, b.w, 1, p.line, 0);
            self.label(
                b.x + 2,
                y + 1,
                label_w - 4,
                height - 4,
                font,
                p.fg,
                m.label,
                false,
            );
            self.meter(
                Bounds::new(
                    b.x + label_w,
                    y + height / 2 - 3,
                    b.w - label_w - value_w - 8,
                    5,
                ),
                p,
                m,
                radius,
            );
            self.value(
                Bounds::new(b.x + b.w - value_w, y + 1, value_w - 2, height - 4),
                p,
                m,
                font,
                true,
            );
        }
        self.block(b.x, b.y + entries.len() as i32 * height, b.w, 1, p.line, 0);
    }

    fn begin(&mut self, to: HDC, size: (i32, i32), p: &Palette) -> Option<(i32, i32, i32)> {
        if size.0 <= 0 || size.1 <= 0 || !self.buffer(to, size) {
            return None;
        }
        let (w, h) = (self.logical(size.0), self.logical(size.1));
        let saved = unsafe { SaveDC(self.dc) };
        unsafe {
            SetBkMode(self.dc, TRANSPARENT as i32);
        }
        self.block(0, 0, w + 2, h + 2, p.bg, 0);
        if let Some(background) = self.skin.background {
            background(self, Bounds::new(0, 0, w + 2, h + 2), p);
        }
        Some((w, h, saved))
    }

    fn end(&self, to: HDC, size: (i32, i32), saved: i32) {
        unsafe {
            BitBlt(to, 0, 0, size.0, size.1, self.dc, 0, 0, SRCCOPY);
            RestoreDC(self.dc, saved);
        }
    }

    pub fn paint(
        &mut self,
        to: HDC,
        size: (i32, i32),
        p: &Palette,
        snapshot: &Snapshot,
        config: &Config,
    ) {
        let Some((w, h, saved)) = self.begin(to, size, p) else {
            return;
        };
        let o = Overview::new(snapshot, config);
        let skin = config.skin();
        let fluent = skin == SkinId::FluentSovereign;
        let compact = h < 510;
        let hero_height = if compact { 72 } else { 129 };
        let inner = overview_bounds(w, h, skin);
        if !fluent && self.skin.background.is_none() {
            self.block(
                inner.x,
                inner.y,
                inner.w,
                inner.h,
                p.card,
                self.skin.row.radius,
            );
        }
        (self.skin.hero)(
            self,
            Bounds::new(inner.x + 8, inner.y + 5, inner.w - 16, hero_height),
            p,
            &o,
        );
        let readings_y = inner.y + hero_height + 13;
        let mut readings = Bounds::new(
            inner.x + 8,
            readings_y,
            inner.w - 16,
            inner.y + inner.h - readings_y - 8,
        );
        if h < 435 {
            self.short_readings(readings, p, &o);
        } else if fluent || skin == SkinId::LotusInInk {
            (self.skin.readings)(self, readings, p, &o);
        } else {
            let status_height = if compact { 26 } else { 52 };
            readings.h -= status_height;
            (self.skin.readings)(self, readings, p, &o);
            let status_y = readings.y + readings.h;
            if compact {
                self.status_line(
                    Bounds::new(readings.x, status_y, readings.w, status_height),
                    p,
                    &o,
                );
            } else {
                self.status_columns(inner, status_y, p, &o);
            }
        }
        let activity_y = inner.y + inner.h + 12;
        let activity_height = h - FOOTER - activity_y - 8;
        if activity_height >= 110 && !snapshot.activity.top_memory.is_empty() {
            let area = Bounds::new(inner.x + 8, activity_y, inner.w - 16, activity_height);
            self.memory_processes(area, p, snapshot);
        }
        self.navigation(w, h, p, Panel::Overview);
        self.end(to, size, saved);
    }

    fn short_readings(&mut self, b: Bounds, p: &Palette, o: &Overview<'_>) {
        let face = (self.skin.list_surface)(p);
        let radius = self.skin.row.radius;
        let gap = 4;
        let col = (b.w - gap) / 2;
        let row = ((b.h - 26 - 3 * gap) / 3).min(64);
        let labels = [
            "CPU temp",
            "GPU temp",
            "CPU utility",
            "Commit",
            "VRAM",
            "Free RAM",
        ];
        for (i, m) in o.readings.iter().enumerate() {
            let x = b.x + i as i32 % 2 * (col + gap);
            let y = b.y + i as i32 / 2 * (row + gap);
            self.block(x, y, col, row, face.line, radius);
            self.block(x + 1, y + 1, col - 2, row - 2, face.card, radius);
            let measured = self.text_width(0, labels[i]);
            let label_w = self.logical(measured) + 3;
            self.label(
                x + 7,
                y + 1,
                label_w,
                row - 8,
                0,
                face.sub,
                labels[i],
                false,
            );
            self.value(
                Bounds::new(x + label_w + 9, y + 1, col - label_w - 16, row - 8),
                &face,
                m,
                0,
                true,
            );
            self.meter(
                Bounds::new(x + 7, y + row - 7, col - 14, 3),
                &face,
                m,
                radius,
            );
        }
        let y = b.y + 3 * (row + gap);
        self.status_line(Bounds::new(b.x, y, b.w, 26), p, o);
    }

    fn status_line(&mut self, b: Bounds, p: &Palette, o: &Overview<'_>) {
        let half = b.w / 2;
        self.formatted(
            b.x,
            b.y,
            half,
            b.h,
            0,
            p.fg,
            format_args!("Keep-awake  {}", o.keep_awake_label()),
            false,
        );
        self.formatted(
            b.x + half,
            b.y,
            b.w - half,
            b.h,
            0,
            p.fg,
            format_args!("Resource holds  {}", o.snapshot.holders.len()),
            true,
        );
    }

    fn memory_processes(&mut self, b: Bounds, p: &Palette, snapshot: &Snapshot) {
        let surface = (self.skin.list_surface)(p);
        // A section label, not the page title: the Overview hero must stay the largest heading.
        self.block(b.x + 2, b.y + 12, 3, 20, surface.accent, 2);
        self.label(
            b.x + 14,
            b.y + 4,
            b.w - 20,
            36,
            0,
            surface.fg,
            "Memory by process",
            false,
        );
        let count = ((b.h - 46) / 32).min(5) as usize;
        for (i, proc) in snapshot.activity.top_memory.iter().take(count).enumerate() {
            let y = b.y + 46 + i as i32 * 32;
            self.block(b.x, y, b.w, 32, surface.card, self.skin.row.radius);
            self.label(b.x + 10, y, b.w - 120, 31, 1, surface.fg, &proc.name, false);
            self.formatted(
                b.x + b.w - 105,
                y,
                95,
                31,
                1,
                surface.fg,
                format_args!("{:.2} GiB", proc.working_set_gb),
                true,
            );
            self.block(b.x + 8, y + 31, b.w - 16, 1, surface.line, 0);
        }
    }

    fn status_columns(&mut self, inner: Bounds, y: i32, p: &Palette, o: &Overview<'_>) {
        let cols = (inner.w - 16) / 2;
        self.label(inner.x + 8, y, cols, 23, 4, p.sub, "Keep awake", false);
        self.label(
            inner.x + 8,
            y + 21,
            cols,
            23,
            0,
            p.fg,
            o.keep_awake_label(),
            false,
        );
        self.label(
            inner.x + 8 + cols,
            y,
            cols,
            23,
            4,
            p.sub,
            "Resource holds",
            true,
        );
        self.formatted(
            inner.x + 8 + cols,
            y + 21,
            cols,
            23,
            0,
            p.fg,
            format_args!("{}", o.snapshot.holders.len()),
            true,
        );
    }

    pub fn paint_list(
        &mut self,
        to: HDC,
        size: (i32, i32),
        p: &Palette,
        list: &List,
        panel: Panel,
    ) {
        let Some((w, h, saved)) = self.begin(to, size, p) else {
            return;
        };
        let rows = self.skin.row;
        let page = Bounds::new(16, 5, w - 36, h - 51);
        let surface = (self.skin.list_surface)(p);
        let fleet_title;
        let title = match panel {
            Panel::Connect => "Connect your AI apps",
            Panel::Appearance => "Appearance",
            Panel::Fleet => {
                let n = list
                    .lines
                    .iter()
                    .filter(|line| matches!(line.fleet, Some(crate::fleet::Row::Machine { .. })))
                    .count();
                fleet_title = format!("Fleet · {n} machine{}", if n == 1 { "" } else { "s" });
                &fleet_title
            }
            _ => "Details",
        };
        let header = Bounds::new(page.x, page.y, page.w, TOP - page.y - 4);
        (self.skin.list_header)(self, header, &surface, title);
        let button_w = crate::panels::button_width(w);
        let clip = unsafe { SaveDC(self.dc) };
        unsafe { IntersectClipRect(self.dc, 0, self.px(TOP), size.0, self.px(h - FOOTER)) };
        let mut y = TOP - list.scroll;
        for line in &list.lines {
            let height = line.height();
            if y + height > TOP && y < h - FOOTER {
                let p = &surface;
                let accent = match line.tone {
                    Tone::Normal => p.fg,
                    Tone::Muted => p.sub,
                    Tone::Good => p.accent,
                    Tone::Warning => p.warm,
                    Tone::Error => p.hot,
                };
                if line.section {
                    self.block(page.x, y + 1, page.w, height - 2, p.tint, rows.radius);
                    self.block(page.x + 4, y + 7, 3, height - 14, p.accent, rows.radius);
                    self.label(28, y, w - 54, height, 0, p.fg, &line.title, false);
                } else {
                    if rows.border {
                        self.block(16, y + 1, w - 36, height - 3, p.line, rows.radius);
                        self.block(17, y + 2, w - 38, height - 5, p.card, rows.radius);
                    } else {
                        self.block(page.x, y, page.w, height, p.card, 0);
                        self.block(22, y + height - 1, w - 48, 1, p.line, 0);
                    }
                    let x = if let Some(glyph) = line.glyph {
                        self.block(
                            26,
                            y + 9,
                            29,
                            29,
                            p.tint,
                            if rows.sockets { 28 } else { rows.radius },
                        );
                        self.text(Bounds::new(26, y + 9, 29, 29), 0, accent, glyph, DT_CENTER);
                        69
                    } else {
                        28
                    };
                    let left_width = w
                        - x
                        - 38
                        - if line.button.is_some() {
                            button_w + 6
                        } else {
                            0
                        };
                    if let Some(row) = &line.fleet {
                        row.paint(
                            self,
                            Bounds::new(x, y, left_width, height),
                            p,
                            line,
                            rows.radius,
                        );
                    } else if line.detail.is_empty() {
                        self.label(x, y, left_width, height, 1, accent, &line.title, false);
                    } else if w >= 500
                        && rows.columns
                        && line.button.is_none()
                        && panel != Panel::Appearance
                    {
                        let title_width = left_width / 3;
                        self.label(x, y, title_width, height, 1, p.fg, &line.title, false);
                        self.label(
                            x + title_width + 5,
                            y,
                            left_width - title_width - 5,
                            height,
                            4,
                            accent,
                            &line.detail,
                            true,
                        );
                    } else {
                        self.label(x, y + 3, left_width, 22, 2, p.fg, &line.title, false);
                        self.label(x, y + 24, left_width, 21, 4, accent, &line.detail, false);
                    }
                    if let Some(button) = &line.button {
                        let x = w - button_w - 30;
                        let focused = list.focused.as_ref() == Some(&button.action);
                        let hovered = list.hover.as_ref() == Some(&button.action);
                        let pressed = list.pressed.as_ref() == Some(&button.action);
                        let rank = match button.action {
                            Action::ConnectAll | Action::Done => Rank::Primary,
                            Action::Release(_)
                            | Action::Unload(_)
                            | Action::Change(_, crate::connect::Change::Remove) => Rank::Link,
                            _ => Rank::Neutral,
                        };
                        self.key(
                            Bounds::new(x, y + 7, button_w, height - 14),
                            p,
                            rank,
                            button.caption,
                            (focused, hovered, pressed),
                        );
                    }
                }
            }
            y += height;
        }
        let range = list.max_scroll(h);
        if range > 0 {
            let available = h - TOP - FOOTER;
            let thumb = (available * available / (range + available)).max(22);
            self.block(w - 12, TOP, 4, available, p.card, 4);
            self.block(
                w - 12,
                TOP + (available - thumb) * list.scroll.min(range) / range,
                4,
                thumb,
                p.line,
                4,
            );
        }
        unsafe { RestoreDC(self.dc, clip) };
        if let Some(hint) = list.hint() {
            self.block(16, h - FOOTER, w - 36, 30, p.tint, 7);
            self.label(24, h - FOOTER, w - 48, 30, 4, p.fg, hint, false);
        } else if let Some((ok, message)) = &list.feedback {
            self.formatted(
                20,
                h - FOOTER,
                w - 42,
                30,
                4,
                if *ok { p.accent } else { p.hot },
                format_args!("{}  {message}", if *ok { "✓" } else { "!" }),
                false,
            );
        }
        self.navigation(w, h, p, panel);
        self.end(to, size, saved);
    }

    fn key(
        &mut self,
        b: Bounds,
        p: &Palette,
        rank: Rank,
        title: &str,
        (focused, hovered, pressed): (bool, bool, bool),
    ) {
        let key = self.skin.keys;
        let fill = match (pressed, hovered, rank) {
            (true, _, _) => p.button_pressed,
            (false, true, _) => p.button_hover,
            (_, _, Rank::Primary) if key.active_fill => p.accent,
            _ => p.tint,
        };
        let text =
            if (p.contrast && pressed) || (fill == p.accent && key.active_fill && !p.contrast) {
                p.selected_text
            } else {
                p.fg
            };
        if focused || !matches!(rank, Rank::Link) || hovered || pressed {
            self.block(
                b.x,
                b.y,
                b.w,
                b.h,
                if focused { p.accent } else { p.line },
                key.radius,
            );
            let inside = b.inset(if focused { 2 } else { 1 });
            self.block(inside.x, inside.y, inside.w, inside.h, fill, key.radius);
            if key.bevel && !p.contrast {
                self.block(inside.x + 3, inside.y, inside.w - 6, 1, p.sub, 0);
            }
        }
        self.text(b.inset(3), 0, text, title, DT_CENTER);
    }

    fn navigation(&mut self, w: i32, h: i32, p: &Palette, panel: Panel) {
        self.block(0, h - 46, w, 46, p.card, 0);
        self.block(0, h - 46, w, 1, p.line, 0);
        for (i, (page, title)) in Panel::NAVIGATION.into_iter().enumerate() {
            let count = Panel::NAVIGATION.len() as i32;
            let left = i as i32 * w / count;
            let right = (i as i32 + 1) * w / count;
            let inset = if w < 480 { 2 } else { 6 };
            let b = Bounds::new(left + inset, h - 39, right - left - inset * 2, 31);
            let active = panel == page;
            if active {
                self.block(b.x, b.y, b.w, b.h, p.tint, self.skin.keys.radius);
                self.block(b.x + b.w / 3, b.y + b.h - 2, b.w / 3, 2, p.accent, 0);
            }
            let mut font = if active { 0 } else { 1 };
            if w < 480 && self.text_width(font, title) > self.px(b.w) {
                font = 4;
            }
            self.text(b, font, p.fg, title, DT_CENTER);
        }
    }

    pub fn release_buffer(&mut self) {
        unsafe {
            if !self.dc.is_null() {
                if !self.original.is_null() {
                    SelectObject(self.dc, self.original);
                }
                DeleteDC(self.dc);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
        }
        self.dc = null_mut();
        self.bitmap = null_mut();
        self.original = null_mut();
        self.size = (0, 0);
        self.clear_artwork();
    }
}
impl Drop for Renderer {
    fn drop(&mut self) {
        self.release_buffer();
        unsafe {
            for f in self.fonts {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Rank {
    Primary,
    Neutral,
    Link,
}

#[cfg(test)]
mod tests;
