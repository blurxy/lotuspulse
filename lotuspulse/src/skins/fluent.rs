use super::{Font, Keys, Rows, Skin};
use crate::{
    dashboard::{Bounds, Overview, Renderer},
    palette::{Palette, rgb},
    tray::{IconColors, Ink, TrayState, extra_mark, from_bool, polygon, rect, segments},
};

const NAME: &str = "Fluent Sovereign";
const CREDIT: &str = "Designed by Gemini 4 Hydrogen";

pub static SKIN: Skin = Skin {
    name: NAME,
    credit: CREDIT,
    palette: [
        Palette::from_hex([
            0xf3f3f3, 0xffffff, 0xe2e2e2, 0x1a1a1a, 0x5c5c5c, 0x0f6cbd, 0xb84205, 0xc42b1c,
            0xf7f7f7, 0xe9eff4, 0xd7e5f1, 0xffffff,
        ]),
        Palette::from_hex([
            0x141414, 0x202020, 0x333333, 0xffffff, 0xb8b8b8, 0x2b88d8, 0xff9f43, 0xff8a79,
            0x282828, 0x343434, 0x414141, 0x141414,
        ]),
    ],
    fonts: [
        Font("Segoe UI Variable Text", 15, 700),
        Font("Segoe UI Variable Text", 14, 400),
        Font("Segoe UI Variable Text", 18, 400),
        Font("Segoe UI Variable Display", 25, 700),
        Font("Segoe UI Variable Text", 13, 400),
        Font("Segoe UI Light", 56, 300),
        Font("Segoe UI Variable Text", 28, 600),
    ],
    hero,
    readings,
    background: None,
    list_header,
    list_surface: |p| *p,
    row: Rows {
        radius: 9,
        border: true,
        columns: false,
        sockets: false,
    },
    keys: Keys {
        radius: 8,
        active_fill: true,
        bevel: false,
    },
    glyph,
    tray_colors,
    crisp_tray: false,
    toast_body: |_, body| format!("{body} Open Details for live readings."),
};

fn glyph(state: TrayState, x: f32, y: f32) -> Ink {
    match state {
        TrayState::Ready => from_bool(
            polygon(
                x,
                y,
                &[
                    (8., 1.4),
                    (10., 5.),
                    (10., 8.),
                    (8., 11.),
                    (6., 8.),
                    (6., 5.),
                ],
            ) || polygon(
                x,
                y,
                &[
                    (1.6, 4.8),
                    (4.3, 5.9),
                    (5.1, 8.3),
                    (7., 11.4),
                    (3.6, 10.9),
                    (2., 8.5),
                ],
            ) || polygon(
                16. - x,
                y,
                &[
                    (1.6, 4.8),
                    (4.3, 5.9),
                    (5.1, 8.3),
                    (7., 11.4),
                    (3.6, 10.9),
                    (2., 8.5),
                ],
            ) || rect(x, y, 2., 12.5, 14., 14.),
        ),
        TrayState::Held => {
            let corner = (x.clamp(5., 11.), y.clamp(5., 11.));
            if (x - corner.0).powi(2) + (y - corner.1).powi(2) > 3.5f32.powi(2) {
                Ink::Empty
            } else if segments(
                x,
                y,
                &[
                    (3., 8.),
                    (5.5, 8.),
                    (7., 4.2),
                    (9., 11.6),
                    (10.5, 8.),
                    (13., 8.),
                ],
                1.15,
            ) {
                Ink::Mark
            } else {
                Ink::Face
            }
        }
        TrayState::CpuHot => {
            if !polygon(x, y, &[(8., 1.), (15.2, 14.), (0.8, 14.)]) {
                Ink::Empty
            } else if rect(x, y, 7.2, 6., 8.8, 10.) || rect(x, y, 7.2, 11.1, 8.8, 12.4) {
                Ink::Mark
            } else {
                Ink::Face
            }
        }
        TrayState::Unknown => {
            let (dx, dy) = (x - 8., y - 8.);
            let r2 = dx * dx + dy * dy;
            let angle = dy.atan2(dx);
            from_bool(
                ((29. ..=47.).contains(&r2) && (angle * 5.).cos() > -0.36)
                    || rect(x, y, 4.6, 7.35, 11.4, 8.65),
            )
        }
        _ => extra_mark(state, x, y),
    }
}

fn tray_colors(state: TrayState, dark: bool) -> IconColors {
    let color = match (state.shape(), dark) {
        (TrayState::Ready, true) => 0x23b223,
        (TrayState::Ready, false) => 0x107c10,
        (TrayState::Held, true) => 0x2b88d8,
        (TrayState::Held, false) => 0x0f6cbd,
        (TrayState::CpuHot, true) => 0xe74856,
        (TrayState::CpuHot, false) => 0xc42b1c,
        (TrayState::Unknown, true) => 0xa19f9d,
        (TrayState::Unknown, false) => 0x5c5a58,
        (_, true) => 0xff9f43,
        (_, false) => 0xb84205,
    };
    IconColors(rgb(color), rgb(0xffffff), rgb(color))
}

fn label_width(r: &mut Renderer, font: usize, text: &str) -> i32 {
    let px = r.text_width(font, text);
    r.logical(px) + 1
}

fn hero(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    let [body, well] = if p.contrast {
        [p.card, p.tint]
    } else {
        match o.state.shape() {
            TrayState::Ready => [rgb(0x107c10), rgb(0x0b5a0b)],
            TrayState::Held => [rgb(0x0f6cbd), rgb(0x0b4f8a)],
            TrayState::Unknown => [rgb(0x5c5a58), rgb(0x43413f)],
            TrayState::CpuHot | TrayState::Pressure => [rgb(0xc42b1c), rgb(0x961f13)],
            _ => [rgb(0xa43b0b), rgb(0x7b2e0b)],
        }
    };
    let text = if p.contrast { p.fg } else { rgb(0xffffff) };
    r.block(
        b.x,
        b.y,
        b.w,
        b.h,
        if p.contrast { p.line } else { body },
        10,
    );
    r.block(b.x + 1, b.y + 1, b.w - 2, b.h - 2, body, 9);
    let badge = o.state.heading().to_uppercase();
    let badge_w = label_width(r, 0, &badge) + 38;
    r.block(b.x + 13, b.y + 10, badge_w, 23, text, 6);
    r.glyph(
        Bounds::new(b.x + 19, b.y + 14, 15, 15),
        o.state,
        IconColors(body, text, body),
    );
    r.label(b.x + 39, b.y + 10, badge_w - 28, 23, 0, body, &badge, false);
    if b.h < 100 {
        r.label(
            b.x + 13,
            b.y + 34,
            b.w - 26,
            32,
            3,
            text,
            &o.headline,
            false,
        );
        r.label(
            b.x + badge_w + 22,
            b.y + 10,
            b.w - badge_w - 35,
            23,
            4,
            text,
            &o.secondary,
            true,
        );
        return;
    }
    let mut headline_w = b.w - 26;
    if o.state == TrayState::Held
        && let Some(hold) = o.snapshot.holders.first()
    {
        let age = o
            .snapshot
            .reading
            .sampled_at
            .saturating_sub(hold.claimed_at);
        let (time, unit) = if age < 60 {
            (age, "s held")
        } else {
            (age / 60, "min held")
        };
        let number = time.to_string();
        let number_w = label_width(r, 5, &number);
        let unit_w = label_width(r, 4, unit);
        let right = b.x + b.w - 14;
        let x = right - unit_w - number_w - 5;
        headline_w = x - b.x - 20;
        r.label(x, b.y + 12, number_w + 1, 58, 5, text, &number, false);
        r.label(right - unit_w, b.y + 34, unit_w, 23, 4, text, unit, true);
    }
    r.label(
        b.x + 13,
        b.y + 35,
        headline_w,
        35,
        3,
        text,
        &o.headline,
        false,
    );
    r.label(
        b.x + 13,
        b.y + 69,
        b.w - 26,
        21,
        1,
        text,
        &o.secondary,
        false,
    );

    let strip = Bounds::new(b.x + 10, b.y + b.h - 32, b.w - 20, 24);
    r.block(strip.x, strip.y, strip.w, strip.h, well, 5);
    let m = &o.readings;
    if let Some((cpu, gpu)) = m[0].limit.zip(m[1].limit) {
        r.formatted(
            strip.x + 8,
            strip.y,
            strip.w / 2,
            strip.h,
            4,
            text,
            format_args!("Limits  CPU {cpu:.0}° · GPU {gpu:.0}°"),
            false,
        );
    }
    let ram: f64 = o
        .snapshot
        .holders
        .iter()
        .fold(0.0, |sum, h| sum + h.budget.ram_gb);
    r.formatted(
        strip.x + strip.w / 2,
        strip.y,
        strip.w - strip.w / 2 - 8,
        strip.h,
        4,
        text,
        format_args!("{ram:.1} GiB RAM reserved"),
        true,
    );
}

#[derive(Clone, Copy)]
enum Badge {
    Good,
    Info,
    Alert,
    Unknown,
}

impl Badge {
    fn colors(self, p: &Palette) -> (u32, u32) {
        if p.contrast {
            return (p.card, p.fg);
        }
        let dark = p.bg == rgb(0x141414);
        let (bg, fg) = match (self, dark) {
            (Self::Good, true) => (0x133913, 0x6ccb5f),
            (Self::Good, false) => (0xdff6dd, 0x107c10),
            (Self::Info, true) => (0x0f2f4c, 0x6bb7ff),
            (Self::Info, false) => (0xe3f0fc, 0x0f6cbd),
            (Self::Alert, true) => (0x3d1f0d, 0xff9f43),
            (Self::Alert, false) => (0xfff0e5, 0xb84205),
            (Self::Unknown, true) => (0x2b2a29, 0xa19f9d),
            (Self::Unknown, false) => (0xededec, 0x5c5a58),
        };
        (rgb(bg), rgb(fg))
    }

    // Right anchor leaves the remaining width for the adjacent telemetry label.
    fn paint(self, r: &mut Renderer, right: i32, y: i32, p: &Palette, label: &str) -> i32 {
        let w = label_width(r, 4, label) + 28;
        let x = right - w;
        let (bg, fg) = self.colors(p);
        r.block(x, y, w, 21, if p.contrast { fg } else { bg }, 6);
        r.block(x + 1, y + 1, w - 2, 19, bg, 5);
        let points: &[(i32, i32)] = match self {
            Self::Good => &[(0, 5), (3, 8), (9, 1)],
            Self::Info => &[(0, 5), (5, 0), (10, 5), (5, 10), (0, 5)],
            Self::Alert => &[(0, 9), (5, 0), (10, 9), (0, 9)],
            Self::Unknown => &[(1, 5), (9, 5)],
        };
        r.stroke(x + 6, y + 5, points, fg);
        r.label(x + 19, y, w - 22, 21, 4, fg, label, false);
        x
    }
}

fn card(r: &Renderer, b: Bounds, p: &Palette) {
    r.block(b.x, b.y, b.w, b.h, p.line, 8);
    r.block(b.x + 1, b.y + 1, b.w - 2, b.h - 2, p.card, 7);
    if !p.contrast {
        let hi = if p.bg == rgb(0x141414) {
            0x3f3f3f
        } else {
            0xcccccc
        };
        r.block(b.x + 4, b.y, b.w - 8, 1, rgb(hi), 0);
    }
}

#[derive(Clone, Copy)]
enum Device {
    Cpu,
    Gpu,
    Ram,
    Vram,
}

impl Device {
    fn title(self) -> &'static str {
        match self {
            Self::Cpu => "CPU Temp",
            Self::Gpu => "GPU Temp",
            Self::Ram => "Memory",
            Self::Vram => "VRAM",
        }
    }

    fn draw(self, r: &Renderer, x: i32, y: i32, color: u32) {
        let line = |points: &[(i32, i32)]| r.stroke(x, y, points, color);
        match self {
            Self::Cpu => {
                line(&[(3, 3), (12, 3), (12, 12), (3, 12), (3, 3)]);
                for n in [5, 8, 11] {
                    line(&[(n, 0), (n, 3)]);
                    line(&[(n, 12), (n, 15)]);
                    line(&[(0, n), (3, n)]);
                    line(&[(12, n), (15, n)]);
                }
            }
            Self::Gpu => {
                line(&[(0, 2), (2, 2), (2, 12), (15, 12), (15, 4), (2, 4)]);
                line(&[(6, 7), (8, 5), (11, 7), (11, 9), (8, 11), (6, 9), (6, 7)]);
            }
            Self::Ram => {
                line(&[(0, 4), (15, 4), (15, 11), (0, 11), (0, 4)]);
                for n in [3, 7, 11] {
                    line(&[(n, 6), (n, 9)]);
                    line(&[(n, 11), (n, 14)]);
                }
            }
            Self::Vram => {
                line(&[(0, 6), (7, 2), (15, 6), (8, 10), (0, 6)]);
                line(&[(0, 9), (8, 13), (15, 9)]);
            }
        }
    }
}

struct Tile {
    device: Device,
    value: crate::dashboard::Reading,
    ceiling: String,
    side: String,
    side_label: &'static str,
    footer: String,
    fraction: Option<f64>,
    accent: u32,
    badge: (Badge, &'static str),
}

fn checked_status(
    value: Option<f64>,
    limit: Option<f64>,
    normal: &'static str,
    alert: &'static str,
) -> (Badge, &'static str) {
    match value.zip(limit) {
        Some((v, max)) if v >= max => (Badge::Alert, alert),
        Some(_) => (Badge::Good, normal),
        None => (Badge::Unknown, "No data"),
    }
}

fn thermal(entry: &crate::dashboard::Reading, cpu_load: Option<f64>, cpu: bool) -> Tile {
    let margin = entry
        .limit
        .zip(entry.value)
        .map(|(limit, value)| limit - value);
    let ceiling = entry
        .limit
        .map_or_else(String::new, |n| format!("Limit {n:.0} °C"));
    let (side, side_label, footer) = if cpu {
        (
            cpu_load.map(|n| format!("{n:.0}%")),
            "CPU load",
            margin.map(|n| {
                if n < 0. {
                    format!("{:.0} °C over limit", -n)
                } else {
                    format!("{n:.0} °C headroom")
                }
            }),
        )
    } else {
        (
            margin.map(|n| format!("{:.0}°", n.abs())),
            if margin.is_some_and(|n| n < 0.) {
                "Over limit"
            } else {
                "Headroom"
            },
            margin.map(|n| {
                if n > 0. {
                    "Below heat limit"
                } else {
                    "Heat limit reached"
                }
                .to_string()
            }),
        )
    };
    Tile {
        device: if cpu { Device::Cpu } else { Device::Gpu },
        value: crate::dashboard::Reading { ..*entry },
        ceiling,
        side: side.unwrap_or_default(),
        side_label,
        footer: footer.unwrap_or_default(),
        fraction: entry.fraction(),
        accent: if cpu { 0x0f6cbd } else { 0x107c10 },
        badge: checked_status(
            entry.value,
            entry.limit,
            if cpu { "Cool" } else { "Nominal" },
            "Hot",
        ),
    }
}

fn draw_tile(r: &mut Renderer, b: Bounds, p: &Palette, t: Tile) {
    card(r, b, p);
    let a = b.inset(12);
    let ceiling_w = label_width(r, 4, &t.ceiling) + 2;
    t.device.draw(r, a.x, a.y, p.fg);
    r.label(
        a.x + 21,
        a.y - 3,
        a.w - ceiling_w - 25,
        20,
        0,
        p.fg,
        t.device.title(),
        false,
    );
    r.label(
        a.x + a.w - ceiling_w,
        a.y - 3,
        ceiling_w,
        20,
        4,
        p.sub,
        &t.ceiling,
        true,
    );

    let bar_y = b.y + b.h - 40;
    let number = Bounds::new(a.x, a.y + 18, a.w, bar_y - a.y - 22);
    let side_w = label_width(r, 4, t.side_label).max(label_width(r, 2, &t.side)) + 2;
    let main_w = number.w - side_w - 6;
    let wide_value = t.value.value.is_some_and(|value| {
        let digits = if t.value.unit == " GiB" { 1 } else { 0 };
        let number = format!("{value:.digits$}");
        label_width(r, 5, &number) + label_width(r, 2, t.value.unit.trim()) + 3 > main_w
    });
    if wide_value && !t.side.is_empty() {
        // At minimum width the annotation moves below the numeral to retain its display size.
        let lower = bar_y - 16;
        let top = number.y - 7;
        r.display_value(
            Bounds::new(number.x, top, number.w, lower - top),
            p,
            &t.value,
        );
        r.formatted(
            a.x,
            lower,
            a.w,
            15,
            4,
            p.sub,
            format_args!("{} {}", t.side, t.side_label),
            true,
        );
    } else {
        r.display_value(
            Bounds {
                w: if t.side.is_empty() { number.w } else { main_w },
                ..number
            },
            p,
            &t.value,
        );
        if !t.side.is_empty() {
            let x = a.x + a.w - side_w;
            let y = number.y + number.h / 2;
            r.label(x, y - 22, side_w, 24, 2, p.fg, &t.side, true);
            r.label(x, y + 2, side_w, 17, 4, p.sub, t.side_label, true);
        }
    }

    let track = if p.contrast {
        p.line
    } else if p.bg == rgb(0x141414) {
        rgb(0x323232)
    } else {
        rgb(0xe4e4e4)
    };
    r.block(a.x, bar_y, a.w, 5, track, 4);
    if p.contrast {
        // Some system palettes use the same color for outlines and text.
        r.block(a.x + 1, bar_y + 1, a.w - 2, 3, p.card, 2);
    }
    if let Some(f) = t.fraction {
        let width = (f.clamp(0., 1.) * a.w as f64).round() as i32;
        if width > 0 {
            let fill = if p.contrast {
                p.fg
            } else if matches!(t.badge.0, Badge::Alert) {
                rgb(0xc42b1c)
            } else {
                rgb(t.accent)
            };
            r.block(a.x, bar_y, width, 5, fill, 4);
        }
    }
    let y = b.y + b.h - 28;
    let chip = t.badge.0.paint(r, a.x + a.w, y, p, t.badge.1);
    r.label(a.x, y, chip - a.x - 4, 21, 4, p.sub, &t.footer, false);
}

fn readings(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    let m = &o.readings;
    let s = &o.snapshot.reading;
    let mut memory_status = checked_status(m[3].value, m[3].limit, "OK", "High commit");
    match m[5].value.zip(m[5].limit) {
        Some((free, floor)) if free <= floor => memory_status = (Badge::Alert, "Low RAM"),
        None if !matches!(memory_status.0, Badge::Alert) => {
            memory_status = (Badge::Unknown, "No data")
        }
        _ => {}
    }
    let gpu_total = s.gpu.as_ref().and_then(|g| g.total_gb).filter(|n| *n > 0.);
    let usage = m[4].value.zip(gpu_total);
    let mut vram_status = checked_status(
        m[4].value,
        m[4].limit.filter(|n| *n > 0.),
        "Ready",
        "Pressure",
    );
    if matches!(vram_status.0, Badge::Good) {
        vram_status.0 = Badge::Info;
    }
    let capacity = |n: Option<f64>| n.map_or_else(String::new, |n| format!("of {n:.1} GiB"));
    let tiles = [
        thermal(&m[0], m[2].value, true),
        thermal(&m[1], None, false),
        Tile {
            device: Device::Ram,
            value: crate::dashboard::Reading {
                value: s.commit_gb,
                unit: " GiB",
                ..m[3]
            },
            ceiling: capacity(s.commit_limit_gb),
            side: m[3].value.map_or_else(String::new, |n| format!("{n:.0}%")),
            side_label: "Committed",
            footer: m[5]
                .value
                .map_or_else(String::new, |n| format!("{n:.1} GiB free")),
            fraction: m[3].value.map(|n| n / 100.),
            accent: 0xca5010,
            badge: memory_status,
        },
        Tile {
            device: Device::Vram,
            value: crate::dashboard::Reading { ..m[4] },
            ceiling: capacity(gpu_total),
            side: usage.map_or_else(String::new, |(u, t)| format!("{:.0}%", u / t * 100.)),
            side_label: "Used",
            footer: usage.map_or_else(String::new, |(u, t)| {
                format!("{:.1} GiB available", (t - u).max(0.))
            }),
            fraction: usage.map(|(u, t)| u / t),
            accent: 0x0f6cbd,
            badge: vram_status,
        },
    ];
    let gap = if b.h < 310 { 5 } else { 10 };
    const STRIP: i32 = 52;
    let col = (b.w - gap) / 2;
    let row = (b.h - STRIP - 2 * gap) / 2;
    let stacked = b.w < 425 || row < 116;
    let stack_height = (b.h - STRIP - 4 * gap) / 4;
    for (i, t) in tiles.into_iter().enumerate() {
        if stacked {
            let cell = Bounds::new(
                b.x,
                b.y + i as i32 * (stack_height + gap),
                b.w,
                stack_height,
            );
            card(r, cell, p);
            let left = cell.x + 9;
            t.device.draw(r, left, cell.y + 6, p.fg);
            r.label(
                left + 21,
                cell.y + 2,
                89,
                23,
                0,
                p.fg,
                t.device.title(),
                false,
            );
            r.value(
                Bounds::new(left + 113, cell.y + 2, cell.w - 237, 24),
                p,
                &t.value,
                2,
                false,
            );
            t.badge
                .0
                .paint(r, cell.x + cell.w - 9, cell.y + 4, p, t.badge.1);
            r.label(left, cell.y + 24, 110, 18, 4, p.sub, &t.ceiling, false);
            let side = if t.side.is_empty() {
                String::new()
            } else {
                format!("{} {}", t.side, t.side_label)
            };
            let side_w = label_width(r, 4, &side) + 2;
            let right = cell.x + cell.w - 9;
            r.label(
                left + 113,
                cell.y + 24,
                right - side_w - left - 119,
                18,
                4,
                p.sub,
                &t.footer,
                false,
            );
            r.label(
                right - side_w,
                cell.y + 24,
                side_w,
                18,
                4,
                p.sub,
                &side,
                true,
            );
            if let Some(f) = t.fraction {
                let width = cell.w - 18;
                r.block(left, cell.y + cell.h - 5, width, 3, p.line, 2);
                let fill = (width as f64 * f.clamp(0., 1.)).round() as i32;
                if fill > 0 {
                    r.block(
                        left,
                        cell.y + cell.h - 5,
                        fill,
                        3,
                        if p.contrast {
                            p.fg
                        } else if matches!(t.badge.0, Badge::Alert) {
                            p.hot
                        } else {
                            rgb(t.accent)
                        },
                        2,
                    );
                }
            }
            continue;
        }
        let (x, y) = ((i % 2) as i32 * (col + gap), (i / 2) as i32 * (row + gap));
        draw_tile(
            r,
            Bounds::new(
                b.x + x,
                b.y + y,
                if x == 0 { col } else { b.w - x },
                if y == 0 { row } else { b.h - STRIP - gap - y },
            ),
            p,
            t,
        );
    }
    let awake = o.snapshot.keep_awake.as_ref();
    let detail = match awake {
        Some(k) if k.error.is_some() => "Power request failed",
        Some(k) if k.active && k.holding_slots => "Active hold",
        Some(k) if k.active && k.active_agent => "Active agent",
        Some(k) if k.active && k.idle_grace => "Idle grace period",
        Some(k) if k.active => "Power request active",
        Some(_) => "No power request",
        None => "Awaiting sample",
    };
    let on = o.keep_awake_label();
    let awake_badge = match on {
        "On" => Badge::Good,
        "Unavailable" => Badge::Alert,
        _ => Badge::Unknown,
    };
    let holds = &o.snapshot.holders;
    let count = format!("{} active", holds.len());
    let hold_name = holds.first().map_or("None", |h| h.agent.as_str());
    for (i, (title, detail, badge, word)) in [
        ("Keep-awake", detail, awake_badge, on),
        (
            "Resource holds",
            hold_name,
            if holds.is_empty() {
                Badge::Unknown
            } else {
                Badge::Info
            },
            count.as_str(),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let x = i as i32 * (col + gap);
        let cell = Bounds::new(
            b.x + x,
            b.y + b.h - STRIP,
            if i == 0 { col } else { b.w - x },
            STRIP,
        );
        card(r, cell, p);
        let left = cell.x + 12;
        if cell.w < 213 {
            r.label(left, cell.y + 3, cell.w - 24, 20, 0, p.fg, title, false);
            let chip = badge.paint(r, cell.x + cell.w - 8, cell.y + 26, p, word);
            r.label(
                left,
                cell.y + 26,
                chip - left - 3,
                20,
                4,
                p.sub,
                detail,
                false,
            );
            continue;
        }
        let chip = badge.paint(r, cell.x + cell.w - 12, cell.y + 15, p, word);
        r.label(left, cell.y + 6, chip - left - 4, 20, 0, p.fg, title, false);
        r.label(
            left,
            cell.y + 26,
            chip - left - 4,
            18,
            4,
            p.sub,
            detail,
            false,
        );
    }
}
fn list_header(r: &mut Renderer, b: Bounds, p: &Palette, title: &str) {
    card(r, b, p);
    r.block(b.x + 9, b.y + 10, 4, b.h - 20, p.accent, 4);
    r.label(b.x + 23, b.y, b.w - 34, b.h, 6, p.fg, title, false);
}
