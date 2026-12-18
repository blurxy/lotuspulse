use crate::{
    palette::{Palette, rgb},
    preferences,
    skins::Skin,
};
use lotuspulse_core::{history::Cause, monitor::Snapshot, wide};
use std::{collections::HashMap, ptr::null_mut};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    UI::{HiDpi::*, WindowsAndMessaging::*},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TrayState {
    Ready,
    Held,
    Busy,
    CpuHot,
    GpuHot,
    BothHot,
    Pressure,
    Warning,
    Unknown,
}

impl TrayState {
    #[cfg(test)]
    pub const ALL: [Self; 7] = [
        Self::Ready,
        Self::Held,
        Self::Busy,
        Self::CpuHot,
        Self::Pressure,
        Self::Warning,
        Self::Unknown,
    ];

    pub fn shape(self) -> Self {
        match self {
            Self::GpuHot | Self::BothHot => Self::CpuHot,
            _ => self,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Busy => "Busy",
            Self::Held => "Slot held",
            Self::CpuHot => "CPU heat",
            Self::GpuHot => "GPU heat",
            Self::BothHot => "CPU and GPU heat",
            Self::Ready => "Headroom available",
            Self::Pressure => "Resource pressure",
            Self::Warning => "Low disk space",
            Self::Unknown => "Readings unavailable",
        }
    }

    pub fn heading(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::BothHot => "Heat alert",
            Self::Unknown => "Reading missing",
            _ => self.label(),
        }
    }

    pub fn tip(self, snapshot: &Snapshot) -> String {
        let r = &snapshot.reading;
        let temperature = |value: Option<f64>| {
            value.map_or_else(|| "unavailable".into(), |v| format!("{v:.0} °C"))
        };
        let gpu = r.gpu.as_ref().and_then(|g| g.temp_c);
        match self {
            Self::CpuHot => format!("CPU heat · {}", temperature(r.cpu_temp_c)),
            Self::GpuHot => format!("GPU heat · {}", temperature(gpu)),
            Self::BothHot => format!(
                "CPU heat · {} / GPU heat · {}",
                temperature(r.cpu_temp_c),
                temperature(gpu)
            ),
            Self::Held => snapshot.holders.first().map_or_else(
                || self.label().into(),
                |h| format!("Slot held · {} · {}", h.agent, h.reason),
            ),
            _ => self.label().into(),
        }
    }
}

pub fn health(s: &Snapshot) -> TrayState {
    let r = &s.reading;
    let cpu_hot = s.pressure.contains(&Cause::CpuHeat);
    let gpu_hot = s.pressure.contains(&Cause::GpuHeat);
    if s.notice.is_some() || r.sampled_at == 0 {
        TrayState::Unknown
    } else if cpu_hot && gpu_hot {
        TrayState::BothHot
    } else if cpu_hot {
        TrayState::CpuHot
    } else if gpu_hot {
        TrayState::GpuHot
    } else if s.disk_alert.low {
        TrayState::Warning
    } else if !s.pressure.is_empty() {
        TrayState::Pressure
    } else if !s.holders.is_empty() {
        TrayState::Held
    } else if r.cpu_temp_c.is_none()
        || r.cpu_pct.is_none()
        || r.commit_pct.is_none()
        || r.gpu
            .as_ref()
            .is_some_and(|g| g.temp_c.is_none() || g.used_gb.is_none())
    {
        TrayState::Unknown
    } else if r.cpu_pct.is_some_and(|n| n >= 55.)
        || r.gpu
            .as_ref()
            .and_then(|g| g.utilization_pct)
            .is_some_and(|n| n >= 55.)
    {
        TrayState::Busy
    } else {
        TrayState::Ready
    }
}

pub struct StableState {
    stable: TrayState,
    pending: Option<TrayState>,
    last_sample: Option<u64>,
}
impl Default for StableState {
    fn default() -> Self {
        Self {
            stable: TrayState::Unknown,
            pending: None,
            last_sample: None,
        }
    }
}
impl StableState {
    pub fn observe(&mut self, sampled_at: u64, state: TrayState) -> bool {
        if self.last_sample == Some(sampled_at) {
            return false;
        }
        let old = self.stable;
        if self.last_sample.is_some_and(|last| sampled_at < last) {
            self.pending = None;
        }
        self.last_sample = Some(sampled_at);
        self.pending = if state == self.stable {
            None
        } else if self.pending == Some(state) {
            self.stable = state;
            None
        } else {
            Some(state)
        };
        old != self.stable
    }

    pub fn state(&self) -> TrayState {
        self.stable
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Empty,
    Face,
    Mark,
    Border,
}

pub type Glyph = fn(TrayState, f32, f32) -> Ink;

pub fn polygon(x: f32, y: f32, points: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let mut prev = points[points.len() - 1];
    for &at in points {
        if (at.1 > y) != (prev.1 > y) && x < (prev.0 - at.0) * (y - at.1) / (prev.1 - at.1) + at.0 {
            inside = !inside;
        }
        prev = at;
    }
    inside
}

pub fn segments(x: f32, y: f32, points: &[(f32, f32)], width: f32) -> bool {
    points.windows(2).any(|p| {
        let (from, to) = (p[0], p[1]);
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let t = (((x - from.0) * dx + (y - from.1) * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
        (x - from.0 - t * dx).powi(2) + (y - from.1 - t * dy).powi(2) <= (width / 2.).powi(2)
    })
}

pub fn rect(x: f32, y: f32, l: f32, t: f32, r: f32, b: f32) -> bool {
    x >= l && x < r && y >= t && y < b
}

pub fn from_bool(ink: bool) -> Ink {
    if ink { Ink::Face } else { Ink::Empty }
}

pub fn extra_mark(state: TrayState, x: f32, y: f32) -> Ink {
    let dx = x - 8.;
    let dy = y - 8.;
    let r2 = dx * dx + dy * dy;
    match state {
        TrayState::Busy => from_bool(r2 < 45. && !rect(x, y, 3., 7., 13., 9.)),
        TrayState::Pressure => {
            from_bool((dx.abs() + dy.abs() < 7.) && !rect(x, y, 5., 7., 11., 9.))
        }
        TrayState::Warning => from_bool(
            rect(x, y, 1.5, 3.5, 14.5, 12.5)
                && !(rect(x, y, 3., 5., 13., 8.) || rect(x, y, 4., 9.5, 6., 11.)),
        ),
        _ => Ink::Empty,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconColors(pub u32, pub u32, pub u32);

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Taskbar {
    pub size: u32,
    pub dark: bool,
}

impl Taskbar {
    pub fn current() -> Self {
        let size = unsafe {
            let bar = FindWindowW(wide("Shell_TrayWnd").as_ptr(), std::ptr::null());
            let dpi = if bar.is_null() {
                GetDpiForSystem()
            } else {
                GetDpiForWindow(bar)
            };
            let requested = GetSystemMetricsForDpi(SM_CXSMICON, dpi.max(96));
            *[16u32, 20, 24, 32]
                .iter()
                .min_by_key(|&&n| (n as i32 - requested).abs())
                .unwrap()
        };
        Self {
            size,
            dark: preferences::taskbar_dark(),
        }
    }

    pub fn colors(self, skin: &Skin, state: TrayState, contrast: Option<Palette>) -> IconColors {
        contrast.map_or_else(
            || (skin.tray_colors)(state, self.dark),
            |p| IconColors(p.fg, p.bg, p.fg),
        )
    }
}

pub fn pixels(skin: &Skin, state: TrayState, size: u32, colors: IconColors) -> Vec<u8> {
    let samples = if skin.crisp_tray { 1 } else { 4 };
    let denom = samples * samples;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    let scale = 16. / size as f32 / samples as f32;
    for y in 0..size {
        for x in 0..size {
            let mut bgra = [0u32; 4];
            for sy in 0..samples {
                for sx in 0..samples {
                    let ink = (skin.glyph)(
                        state.shape(),
                        ((x * samples + sx) as f32 + 0.5) * scale,
                        ((y * samples + sy) as f32 + 0.5) * scale,
                    );
                    let color = match ink {
                        Ink::Empty => continue,
                        Ink::Face => colors.0,
                        Ink::Mark => colors.1,
                        Ink::Border => colors.2,
                    };
                    bgra[0] += (color >> 16) & 255;
                    bgra[1] += (color >> 8) & 255;
                    bgra[2] += color & 255;
                    bgra[3] += 255;
                }
            }
            pixels.extend(bgra.map(|channel| (channel / denom) as u8));
        }
    }
    pixels
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    skin: usize,
    state: TrayState,
    size: u32,
    colors: IconColors,
}

#[derive(Default)]
pub struct Icons(HashMap<Key, HICON>);

impl Icons {
    pub fn get(
        &mut self,
        skin: &'static Skin,
        state: TrayState,
        size: u32,
        colors: IconColors,
    ) -> HICON {
        let key = Key {
            skin: skin as *const Skin as usize,
            state: state.shape(),
            size,
            colors,
        };
        if let Some(icon) = self.0.get(&key) {
            return *icon;
        }
        let pixels = pixels(skin, state, size, colors);
        let icon = unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size as i32,
                    biHeight: -(size as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap =
                CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() {
                return null_mut();
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
            let stride = size.div_ceil(16) * 2;
            let mut mask = vec![0u8; (stride * size) as usize];
            for y in 0..size {
                for x in 0..size {
                    if pixels[((y * size + x) * 4 + 3) as usize] == 0 {
                        mask[(y * stride + x / 8) as usize] |= 1 << (7 - x % 8);
                    }
                }
            }
            let mask = CreateBitmap(size as i32, size as i32, 1, 1, mask.as_ptr().cast());
            let handle = if mask.is_null() {
                null_mut()
            } else {
                let handle = CreateIconIndirect(&ICONINFO {
                    fIcon: 1,
                    hbmColor: bitmap,
                    hbmMask: mask,
                    ..Default::default()
                });
                DeleteObject(mask);
                handle
            };
            DeleteObject(bitmap);
            handle
        };
        if !icon.is_null() {
            self.0.insert(key, icon);
        }
        icon
    }
}

impl Drop for Icons {
    fn drop(&mut self) {
        for icon in self.0.values() {
            unsafe { DestroyIcon(*icon) };
        }
    }
}

pub fn monochrome(dark: bool, accent: u32) -> IconColors {
    if dark {
        IconColors(rgb(0xeee8d9), rgb(0x171715), rgb(accent))
    } else {
        IconColors(rgb(0x25241f), rgb(0xfff8ea), rgb(accent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_hysteresis_requires_two_distinct_consecutive_samples() {
        let mut h = StableState::default();
        assert!(!h.observe(1, TrayState::Ready));
        assert!(!h.observe(1, TrayState::Ready));
        assert!(!h.observe(2, TrayState::Held));
        assert!(!h.observe(3, TrayState::Ready));
        assert!(h.observe(4, TrayState::Ready));
        assert_eq!(h.state(), TrayState::Ready);
        assert!(!h.observe(5, TrayState::CpuHot));
        assert!(h.observe(6, TrayState::CpuHot));
    }

    #[test]
    fn every_tray_shape_differs_without_rgb_at_supported_sizes() {
        for (_, skin) in crate::skins::AVAILABLE {
            for size in [16, 20, 24, 32] {
                let mut shapes = Vec::new();
                for state in TrayState::ALL {
                    // Compare geometric regions, independent of the palette.
                    let step = 16. / size as f32;
                    let shape: Vec<_> = (0..size)
                        .flat_map(|y| {
                            (0..size).map(move |x| {
                                (skin.glyph)(
                                    state,
                                    (x as f32 + 0.5) * step,
                                    (y as f32 + 0.5) * step,
                                )
                            })
                        })
                        .collect();
                    assert!(shape.iter().any(|region| *region != Ink::Empty));
                    assert!(!shapes.contains(&shape), "{} {size} {state:?}", skin.name);
                    shapes.push(shape);
                }
            }
        }
    }
    #[test]
    fn native_icons_render_at_100_and_150_percent() {
        let output = std::env::var_os("LOTUSPULSE_TRAY_CAPTURE");
        let mut cache = Icons::default();
        for (idx, (_, skin)) in crate::skins::AVAILABLE.iter().enumerate() {
            for size in [16u32, 24] {
                let width = size * TrayState::ALL.len() as u32;
                let height = 2 * size;
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: width as i32,
                        biHeight: -(height as i32),
                        biPlanes: 1,
                        biBitCount: 32,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                unsafe {
                    let dc = CreateCompatibleDC(null_mut());
                    assert!(!dc.is_null());
                    let mut bits = null_mut();
                    let bitmap =
                        CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                    assert!(!bitmap.is_null());
                    let original = SelectObject(dc, bitmap);
                    let data = std::slice::from_raw_parts_mut(
                        bits.cast::<u8>(),
                        (width * height * 4) as usize,
                    );
                    for dark in [false, true] {
                        let bg = if dark { 0x18 } else { 0xe7 };
                        let offset = usize::from(dark) * (width * size * 4) as usize;
                        data[offset..offset + (width * size * 4) as usize].fill(bg);
                        for (i, state) in TrayState::ALL.into_iter().enumerate() {
                            let colors = Taskbar { size, dark }.colors(skin, state, None);
                            let icon = cache.get(skin, state, size, colors);
                            assert!(!icon.is_null());
                            assert_eq!(icon, cache.get(skin, state, size, colors));
                            assert_ne!(
                                DrawIconEx(
                                    dc,
                                    (size as usize * i) as i32,
                                    if dark { size as i32 } else { 0 },
                                    icon,
                                    size as i32,
                                    size as i32,
                                    0,
                                    null_mut(),
                                    DI_NORMAL
                                ),
                                0
                            );
                        }
                        GdiFlush();
                        for i in 0..TrayState::ALL.len() {
                            assert!(
                                (0..size as usize).any(|y| {
                                    let start =
                                        offset + y * (width * 4) as usize + i * (size * 4) as usize;
                                    data[start..start + (size * 4) as usize]
                                        .as_chunks::<4>()
                                        .0
                                        .iter()
                                        .any(|px| px[0..3] != [bg; 3])
                                }),
                                "{} {dark} {size} {i}",
                                skin.name
                            );
                        }
                    }
                    if let Some(folder) = &output {
                        std::fs::write(
                            std::path::Path::new(folder).join(format!("tray-{idx}-{size}.bgra")),
                            data,
                        )
                        .unwrap();
                    }
                    SelectObject(dc, original);
                    DeleteObject(bitmap);
                    DeleteDC(dc);
                }
            }
        }
    }
}
