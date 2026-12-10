use super::{Font, Keys, Rows, Skin};
use crate::{
    dashboard::{Bounds, Overview, Reading, Renderer},
    palette::{Palette, rgb},
    tray::{IconColors, Ink, TrayState, extra_mark, from_bool, rect, segments},
};

const NAME: &str = "Phosphor Ledger";
const CREDIT: &str = "Designed by Kimi K3.1 Pro";

pub static SKIN: Skin = Skin {
    name: NAME,
    credit: CREDIT,
    palette: [
        Palette::from_hex([
            0xf0ebdd, 0xe3decf, 0x8c9285, 0x171a16, 0x5b6256, 0x315b25, 0x8a5200, 0xa12d1d,
            0xf0ebdd, 0xf8f4e9, 0xd2cebf, 0xf0ebdd,
        ]),
        Palette::from_hex([
            0x0d100d, 0x151a14, 0x3b4637, 0xd9e4d2, 0x8a9683, 0xb6f36a, 0xffb000, 0xff674d,
            0x1c241a, 0x263123, 0x334330, 0x0d100d,
        ]),
    ],
    fonts: [
        Font("Consolas", 12, 700),
        Font("Consolas", 13, 700),
        Font("Consolas", 15, 700),
        Font("Consolas", 28, 700),
        Font("Consolas", 11, 400),
        Font("Consolas", 31, 700),
        Font("Consolas", 24, 700),
    ],
    hero,
    readings,
    background: None,
    list_header,
    list_surface: |p| *p,
    row: Rows {
        radius: 0,
        border: true,
        columns: true,
        sockets: false,
    },
    keys: Keys {
        radius: 0,
        active_fill: true,
        bevel: false,
    },
    glyph,
    tray_colors,
    crisp_tray: true,
    toast_body: |_, body| format!("{body}\nSee Details for readings."),
};

fn glyph(state: TrayState, x: f32, y: f32) -> Ink {
    match state {
        TrayState::Ready | TrayState::Held => from_bool(
            segments(
                x,
                y,
                &[
                    (1.4, 11.7),
                    (4.9, 6.7),
                    (7.2, 10.1),
                    (9.0, 4.8),
                    (11.0, 9.6),
                    (14.6, 11.7),
                ],
                1.6,
            ) || rect(x, y, 1.2, 11.4, 14.8, 12.8)
                || (state == TrayState::Held && rect(x, y, 10.2, 1.2, 15.2, 6.2)),
        ),
        TrayState::CpuHot => from_bool(
            segments(
                x,
                y,
                &[(1.2, 13.7), (8., 1.8), (14.8, 13.7), (1.2, 13.7)],
                1.5,
            ) || rect(x, y, 7.3, 6.3, 8.7, 9.6)
                || rect(x, y, 7.3, 10.6, 8.7, 12.),
        ),
        TrayState::Unknown => {
            let sx = x.min(16. - x);
            let sy = y.min(16. - y);
            from_bool(
                rect(sx, sy, 1., 1., 5., 2.5)
                    || rect(sx, sy, 1., 1., 2.5, 5.)
                    || segments(
                        x,
                        y,
                        &[
                            (5.5, 5.6),
                            (6.7, 4.3),
                            (9.5, 4.3),
                            (10.4, 5.7),
                            (10.1, 7.1),
                            (8., 8.6),
                            (8., 9.5),
                        ],
                        1.4,
                    )
                    || rect(x, y, 7.3, 11., 8.7, 12.4),
            )
        }
        _ => extra_mark(state, x, y),
    }
}

fn tray_colors(state: TrayState, dark: bool) -> IconColors {
    let color = match (state.shape(), dark) {
        (TrayState::CpuHot, true) => 0xff674d,
        (TrayState::CpuHot, false) => 0xa12d1d,
        (TrayState::Unknown, true) => 0xa5ada0,
        (TrayState::Unknown, false) => 0x666c62,
        (TrayState::Ready | TrayState::Held, true) => 0xb6f36a,
        (TrayState::Ready | TrayState::Held, false) => 0x315b25,
        (_, true) => 0xffb000,
        (_, false) => 0x8a5200,
    };
    IconColors(rgb(color), rgb(color), rgb(color))
}

fn hero(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    let (fill, text) = if p.contrast {
        (p.button_pressed, p.selected_text)
    } else {
        let light = p.bg == rgb(0xf0ebdd);
        match o.state.shape() {
            TrayState::CpuHot => (p.hot, if light { p.bg } else { rgb(0x0d100d) }),
            TrayState::Busy | TrayState::Pressure | TrayState::Warning => {
                (p.warm, if light { p.bg } else { rgb(0x0d100d) })
            }
            _ if light => (rgb(0x171a16), rgb(0xf0ebdd)),
            _ => (rgb(0xb6f36a), rgb(0x0d100d)),
        }
    };
    r.block(b.x, b.y, b.w, b.h, fill, 0);
    let compact = b.h < 100;
    r.glyph(
        Bounds::new(b.x + b.w - 68, b.y + 19, 48, 48),
        o.state,
        IconColors(text, fill, text),
    );
    r.label(
        b.x + 12,
        b.y + 7,
        b.w - 95,
        44,
        3,
        text,
        &o.state.heading().to_uppercase(),
        false,
    );
    r.label(
        b.x + 13,
        b.y + if compact { 40 } else { 54 },
        b.w - 94,
        27,
        2,
        text,
        &o.headline,
        false,
    );
    if compact {
        return;
    }
    r.label(
        b.x + 13,
        b.y + 89,
        b.w - 26,
        25,
        4,
        text,
        &o.secondary,
        false,
    );
}

fn cells(r: &mut Renderer, b: Bounds, p: &Palette, m: &Reading) {
    let mut text = *b"[--------------------]";
    if let Some(n) = m.fraction() {
        let filled = (20. * n.clamp(0., 1.)).round() as usize;
        text[1..1 + filled].fill(b'#');
    }
    r.label(
        b.x,
        b.y,
        b.w,
        b.h,
        4,
        m.tint(p),
        std::str::from_utf8(&text).unwrap(),
        false,
    );
}

fn readings(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    let col = (b.w - 8) / 2;
    for (i, m) in o.readings[..2].iter().enumerate() {
        let x = b.x + (col + 8) * i as i32;
        r.block(x, b.y, col, 103, p.line, 0);
        r.block(x + 1, b.y + 1, col - 2, 101, p.card, 0);
        r.label(
            x + 8,
            b.y + 4,
            col - 16,
            22,
            0,
            p.sub,
            &m.label.to_ascii_uppercase(),
            false,
        );
        let number = Bounds::new(x + 8, b.y + 26, col - 16, 40);
        if let Some(value) = m.value {
            r.formatted(
                number.x,
                number.y,
                number.w,
                number.h,
                5,
                p.fg,
                format_args!("{value:.0}°C"),
                false,
            );
        } else {
            r.value(number, p, m, 5, false);
        }
        cells(r, Bounds::new(x + 8, b.y + 65, col - 16, 18), p, m);
        r.limit(Bounds::new(x + 8, b.y + 82, col - 16, 18), p, m, false);
    }
    let y = b.y + 113;
    let row_h = (b.h - 115) / 4;
    r.block(b.x, y, b.w, row_h * 4 + 2, p.line, 0);
    r.block(b.x + 1, y + 1, b.w - 2, row_h * 4, p.card, 0);
    for (i, m) in o.readings[2..].iter().enumerate() {
        let row = y + i as i32 * row_h;
        r.label(
            b.x + 8,
            row,
            b.w - 235,
            row_h - 1,
            1,
            p.fg,
            &m.label.to_ascii_uppercase(),
            false,
        );
        cells(r, Bounds::new(b.x + b.w - 225, row, 147, row_h - 1), p, m);
        r.value(
            Bounds::new(b.x + b.w - 77, row, 69, row_h - 1),
            p,
            m,
            1,
            true,
        );
        if i != 3 {
            r.block(b.x, row + row_h - 1, b.w, 1, p.line, 0);
        }
    }
}

fn list_header(r: &mut Renderer, b: Bounds, p: &Palette, title: &str) {
    let (fill, text) = if p.contrast {
        (p.card, p.fg)
    } else if p.bg == rgb(0x0d100d) {
        (p.accent, p.bg)
    } else {
        (p.fg, p.card)
    };
    r.block(b.x, b.y, b.w, b.h, fill, 0);
    r.label(
        b.x + 10,
        b.y,
        b.w - 50,
        b.h,
        6,
        text,
        &title.to_uppercase(),
        false,
    );
    r.label(b.x + b.w - 41, b.y, 32, b.h, 0, text, "LP_", true);
}
