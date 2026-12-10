use super::{Font, Keys, Rows, Skin};
use crate::{
    dashboard::{Bounds, Overview, Renderer},
    palette::{Palette, rgb},
    tray::{IconColors, Ink, TrayState, extra_mark, from_bool, monochrome, polygon, rect},
};

const NAME: &str = "Lotus in Ink";
const CREDIT: &str = "Designed by GPT-6.2 Astra";

pub static SKIN: Skin = Skin {
    name: NAME,
    credit: CREDIT,
    palette: [
        Palette::from_hex([
            0xe2dccf, 0xf8f4e9, 0xaaa498, 0x25241f, 0x625e54, 0x25241f, 0x625e54, 0xa23525,
            0xded8ca, 0xede7da, 0xaba699, 0xfff8ea,
        ]),
        Palette::from_hex([
            0x171715, 0x272722, 0x757367, 0xeee8d9, 0xc0baaa, 0xeee8d9, 0xc0baaa, 0xe78469,
            0x46463e, 0x383830, 0x59594d, 0x261e18,
        ]),
    ],
    fonts: [
        Font("Sitka Heading", 16, 600),
        Font("Sitka Heading", 20, 400),
        Font("Sitka Display", 22, 600),
        Font("Sitka Display", 74, 700),
        Font("Sitka Heading", 16, 400),
        Font("Times New Roman", 58, 700),
        Font("Sitka Display", 38, 700),
    ],
    hero,
    readings,
    background: None,
    list_header,
    list_surface: |p| *p,
    row: Rows {
        radius: 0,
        border: false,
        columns: true,
        sockets: false,
    },
    keys: Keys {
        radius: 0,
        active_fill: false,
        bevel: false,
    },
    glyph,
    tray_colors,
    crisp_tray: false,
    toast_body: |_, body| body.into(),
};

fn glyph(state: TrayState, x: f32, y: f32) -> Ink {
    match state {
        TrayState::Ready => {
            let dx = x - 7.9;
            let dy = y - 8.1;
            let r2 = dx * dx + dy * dy;
            from_bool((25. ..=47.).contains(&r2) && !(dx > 1.0 && dy < -2.0 && dx - dy > 6.1))
        }
        TrayState::Held => from_bool(
            polygon(
                x,
                y,
                &[
                    (8., 1.4),
                    (11.2, 6.),
                    (10., 10.),
                    (8., 12.),
                    (6., 10.),
                    (4.8, 6.),
                ],
            ) || polygon(
                x,
                y,
                &[
                    (1.2, 5.5),
                    (4.4, 6.6),
                    (5.5, 10.),
                    (7.5, 12.4),
                    (4., 12.),
                    (2., 9.),
                ],
            ) || polygon(
                16. - x,
                y,
                &[
                    (1.2, 5.5),
                    (4.4, 6.6),
                    (5.5, 10.),
                    (7.5, 12.4),
                    (4., 12.),
                    (2., 9.),
                ],
            ) || rect(x, y, 1.1, 13., 14.9, 14.4),
        ),
        TrayState::CpuHot => {
            if rect(x, y, 2., 1.7, 14., 14.3) {
                if rect(x, y, 7.1, 4., 8.9, 9.8) || rect(x, y, 7.1, 11., 8.9, 12.7) {
                    Ink::Mark
                } else if polygon(x, y, &[(2., 2.), (14., 2.), (14., 3.1), (2., 3.6)]) {
                    Ink::Border
                } else {
                    Ink::Face
                }
            } else {
                Ink::Empty
            }
        }
        TrayState::Unknown => {
            let side = x.min(16. - x);
            from_bool(
                rect(side, y, 2., 3., 3.5, 13.)
                    || rect(side, y, 2., 3., 5.5, 4.6)
                    || rect(side, y, 2., 11.4, 5.5, 13.)
                    || rect(x, y, 5.4, 7.25, 10.6, 8.75),
            )
        }
        _ => extra_mark(state, x, y),
    }
}

fn tray_colors(state: TrayState, dark: bool) -> IconColors {
    let normal = if dark { 0xeee8d9 } else { 0x25241f };
    let cutout = if dark { 0x261e18 } else { 0xfff8ea };
    let face = match state.shape() {
        TrayState::CpuHot => {
            if dark {
                0xe78469
            } else {
                0xa23525
            }
        }
        TrayState::Unknown => {
            if dark {
                0xc0baaa
            } else {
                0x625e54
            }
        }
        _ => return monochrome(dark, normal),
    };
    IconColors(rgb(face), rgb(cutout), rgb(normal))
}

fn list_header(r: &mut Renderer, b: Bounds, p: &Palette, title: &str) {
    r.block(b.x, b.y, b.w, b.h, p.card, 0);
    let mark = Bounds::new(b.x + b.w - 46, b.y + 2, 36, 36);
    if !p.contrast {
        lotus(r, mark, p);
    }
    let font = if r.text_width(6, title) <= r.px(b.w - 60) {
        6
    } else {
        2
    };
    r.label(b.x + 6, b.y, b.w - 60, b.h - 4, font, p.fg, title, false);
    rule(r, b.x + 5, b.y + b.h - 4, b.w - 10, p);
}

fn lotus(r: &mut Renderer, mark: Bounds, p: &Palette) {
    let dark = p.card == SKIN.palette[1].card;
    r.artwork(mark, u64::from(dark), false, |r, b| {
        let (side, bmp): (i32, &[u8]) = match (dark, r.px(b.w)) {
            (false, ..=72) => (72, include_bytes!("../../assets/ink/light-72.bmp")),
            (false, 73..=108) => (108, include_bytes!("../../assets/ink/light-108.bmp")),
            (false, _) => (144, include_bytes!("../../assets/ink/light-144.bmp")),
            (true, ..=72) => (72, include_bytes!("../../assets/ink/dark-72.bmp")),
            (true, 73..=108) => (108, include_bytes!("../../assets/ink/dark-108.bmp")),
            (true, _) => (144, include_bytes!("../../assets/ink/dark-144.bmp")),
        };
        r.draw_bmp24(b, side, bmp);
    });
}

fn rule(r: &Renderer, x: i32, y: i32, width: i32, p: &Palette) {
    r.polygon(x, y, &[(0, 0), (width, 1), (0, 4)], p.fg);
}

fn hero(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    r.block(b.x, b.y, b.w, b.h, p.card, 0);
    let compact = b.h < 100;
    let mark_side = if compact { 40 } else { 72 };
    let title_width = b.w - if p.contrast { 8 } else { mark_side + 28 };
    let title_font = if !compact && r.text_width(3, o.state.heading()) <= r.px(title_width) {
        3
    } else if !compact && r.text_width(6, o.state.heading()) <= r.px(title_width) {
        6
    } else {
        2
    };
    r.label(
        b.x + 4,
        b.y,
        title_width,
        if compact { 39 } else { 70 },
        title_font,
        p.fg,
        o.state.heading(),
        false,
    );
    r.label(
        b.x + 6,
        b.y + if compact { 37 } else { 69 },
        title_width,
        27,
        2,
        p.fg,
        &o.headline,
        false,
    );
    if !compact {
        r.label(
            b.x + 6,
            b.y + 96,
            b.w - 103,
            23,
            4,
            p.sub,
            &o.secondary,
            false,
        );
    }
    if !p.contrast {
        let mark = Bounds::new(b.x + b.w - mark_side - 15, b.y + 12, mark_side, mark_side);
        lotus(r, mark, p);
    }
    rule(r, b.x + 4, b.y + b.h - 6, b.w - 8, p);
}

fn readings(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    let col = (b.w - 26) / 2;
    for (i, m) in o.readings[..2].iter().enumerate() {
        let x = b.x + 6 + (col + 14) * i as i32;
        r.label(x, b.y, col, 29, 2, p.sub, m.label, false);
        r.value(Bounds::new(x, b.y + 29, col, 57), p, m, 5, false);
        r.meter(Bounds::new(x, b.y + 88, col, 5), p, m, 0);
        r.limit(Bounds::new(x, b.y + 95, col, 22), p, m, false);
    }
    r.block(b.x + b.w / 2, b.y + 8, 1, 100, p.line, 0);
    let table = Bounds::new(b.x + 6, b.y + 126, b.w - 12, b.h - 126);
    let metrics = &o.readings[2..];
    let height = table.h / (metrics.len() as i32 + 2);
    // Sitka 20 needs about 30 DIP per row; narrow windows drop to the 16 px face instead of clipping.
    let font = if height >= 30 { 1 } else { 4 };
    r.ledger(table, p, metrics, height, 0, font);
    let x = table.x + 2;
    let w = table.w - 6;
    let y = table.y + metrics.len() as i32 * height;
    r.label(x, y, w / 2, height, font, p.fg, "Keep-awake", false);
    r.label(
        x + w / 2,
        y,
        w - w / 2,
        height,
        font,
        p.fg,
        o.keep_awake_label(),
        true,
    );
    let y = y + height;
    r.block(table.x, y, table.w, 1, p.line, 0);
    r.label(x, y, w / 2, height, font, p.fg, "Resource holds", false);
    r.formatted(
        x + w / 2,
        y,
        w - w / 2,
        height,
        font,
        p.fg,
        format_args!("{}", o.snapshot.holders.len()),
        true,
    );
    r.block(table.x, y + height, table.w, 1, p.line, 0);
}
