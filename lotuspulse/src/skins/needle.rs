use super::{Font, Keys, Rows, Skin};
use crate::{
    dashboard::{Bounds, Overview, Reading, Renderer},
    palette::{Palette, rgb},
    tray::{IconColors, Ink, TrayState, extra_mark, polygon, rect, segments},
};

const NAME: &str = "Needle & Lamp";
const CREDIT: &str = "Designed by Claude Fable 5.2";

pub static SKIN: Skin = Skin {
    name: NAME,
    credit: CREDIT,
    palette: [
        Palette::from_hex([
            0xd5cebf, 0xded8ca, 0xa99c86, 0x26211c, 0x574f44, 0x57402b, 0x754300, 0x9a1a14,
            0xcac2b2, 0xece4d0, 0xb9ad96, 0xf6e7c1,
        ]),
        Palette::from_hex([
            0x1f1c19, 0x272420, 0x4a4238, 0xcfc3ab, 0xa0957f, 0xffb13b, 0xffb13b, 0xff5a1f,
            0x191614, 0x393228, 0x514737, 0x0f0d0c,
        ]),
    ],
    fonts: [
        Font("Bahnschrift SemiCondensed", 12, 600),
        Font("Bahnschrift SemiCondensed", 14, 400),
        Font("Bahnschrift SemiCondensed", 16, 600),
        Font("Bahnschrift SemiCondensed", 31, 700),
        Font("Bahnschrift SemiCondensed", 13, 400),
        Font("Bahnschrift SemiCondensed", 28, 700),
        Font("Bahnschrift SemiCondensed", 27, 600),
    ],
    hero,
    readings,
    background: Some(plate),
    list_header,
    list_surface: glass,
    row: Rows {
        radius: 5,
        border: true,
        columns: true,
        sockets: true,
    },
    keys: Keys {
        radius: 5,
        active_fill: true,
        bevel: true,
    },
    glyph,
    tray_colors,
    crisp_tray: true,
    toast_body: |title, body| {
        if title.starts_with("CPU heat") || title.starts_with("GPU heat") {
            format!("{body} Check the gauges in Details.")
        } else {
            body.into()
        }
    },
};

fn glyph(state: TrayState, x: f32, y: f32) -> Ink {
    if !matches!(
        state,
        TrayState::Ready | TrayState::Held | TrayState::CpuHot | TrayState::Unknown
    ) {
        return extra_mark(state, x, y);
    }
    if !rect(x, y, 1., 2., 15., 14.) {
        return Ink::Empty;
    }
    if !rect(x, y, 2., 3., 14., 13.) {
        return Ink::Border;
    }
    let mark = match state {
        TrayState::Ready => segments(x, y, &[(5., 5.), (9., 12.4)], 1.35),
        TrayState::Held => rect(x, y, 7., 4.5, 9., 12.8) || rect(x, y, 4.3, 10.6, 11.7, 13.),
        TrayState::CpuHot => {
            segments(x, y, &[(7., 12.8), (11.6, 5.5)], 1.9)
                || polygon(x, y, &[(13.9, 4.1), (13.9, 13.), (9.6, 13.)])
        }
        _ => rect(x, y, 4., 7.2, 12., 8.8),
    };
    if mark { Ink::Mark } else { Ink::Face }
}

fn tray_colors(state: TrayState, dark: bool) -> IconColors {
    let face = match state.shape() {
        TrayState::Ready => 0xf6e2a8,
        TrayState::Held => 0xffb13b,
        TrayState::CpuHot => 0xff5a1f,
        TrayState::Unknown => return IconColors(rgb(0x3a332b), rgb(0xf6e7c1), rgb(0x8c8272)),
        _ if dark => 0xffb13b,
        _ => 0x754300,
    };
    IconColors(
        rgb(face),
        rgb(0x17120d),
        rgb(if dark { 0x8c8272 } else { 0x17120d }),
    )
}

fn glass(p: &Palette) -> Palette {
    if p.contrast {
        return *p;
    }
    Palette {
        card: rgb(0x0f0d0c),
        fg: rgb(0xf6e7c1),
        sub: rgb(0xcfc3ab),
        line: rgb(0x4a4238),
        accent: rgb(0xffb13b),
        warm: rgb(0xffb13b),
        hot: rgb(0xff5a1f),
        tint: rgb(0x191614),
        button_hover: rgb(0x393228),
        button_pressed: rgb(0x514737),
        selected_text: rgb(0x0f0d0c),
        ..*p
    }
}

fn plate(r: &mut Renderer, b: Bounds, p: &Palette) {
    if p.contrast {
        return;
    }
    // Blit a prepainted brush grain, including the window-sized solid plate.
    r.artwork(b, 1, false, |r, b| {
        r.block(b.x, b.y, b.w, b.h, p.bg, 0);
        for y in (b.y..b.y + b.h).step_by(4) {
            r.stroke(b.x, y, &[(0, 0), (b.w, 0)], p.card);
            r.stroke(b.x, y + 2, &[(0, 0), (b.w, 0)], p.tint);
        }
    });
}

fn list_header(r: &mut Renderer, b: Bounds, p: &Palette, title: &str) {
    r.block(b.x, b.y, b.w, b.h, p.line, 5);
    let inner = b.inset(2);
    r.block(inner.x, inner.y, inner.w, inner.h, p.card, 4);
    r.label(b.x + 16, b.y, b.w - 50, b.h, 6, p.fg, title, false);
    r.ellipse(
        Bounds::new(b.x + b.w - 25, b.y + b.h / 2 - 5, 10, 10),
        p.accent,
    );
}

fn hero(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    let glass = glass(p);
    let color = o.state_color(&glass);
    r.block(b.x, b.y, b.w, b.h, glass.line, 6);
    r.block(b.x + 1, b.y + 1, b.w - 2, b.h - 2, glass.card, 5);
    if b.h < 100 {
        r.label(
            b.x + 12,
            b.y + 2,
            b.w - 54,
            39,
            3,
            color,
            &o.state.heading().to_uppercase(),
            false,
        );
        r.label(
            b.x + 13,
            b.y + 39,
            b.w - 26,
            25,
            2,
            glass.fg,
            &o.headline,
            false,
        );
        r.glyph(
            Bounds::new(b.x + b.w - 37, b.y + 12, 23, 23),
            o.state,
            IconColors(glass.card, color, color),
        );
        return;
    }
    r.label(
        b.x + 12,
        b.y + 6,
        b.w - 174,
        21,
        0,
        glass.sub,
        "LOTUSPULSE",
        false,
    );
    r.label(
        b.x + 16,
        b.y + 28,
        b.w - 168,
        41,
        3,
        color,
        &o.state.heading().to_uppercase(),
        false,
    );
    r.label(
        b.x + 16,
        b.y + 73,
        b.w - 168,
        22,
        2,
        glass.fg,
        &o.headline,
        false,
    );
    r.label(
        b.x + 16,
        b.y + 99,
        b.w - 168,
        21,
        4,
        glass.sub,
        &o.secondary,
        false,
    );
    let (active, lamps) = match o.state.shape() {
        TrayState::Ready => (0, true),
        TrayState::Held => (1, true),
        TrayState::CpuHot => (2, true),
        TrayState::Unknown => (3, true),
        _ => (4, false),
    };
    for (i, (state, name)) in [
        (TrayState::Ready, "Clear"),
        (TrayState::Held, "Held"),
        (TrayState::CpuHot, "Hot"),
        (TrayState::Unknown, "No reading"),
    ]
    .into_iter()
    .enumerate()
    {
        let x = b.x + b.w - 136;
        let y = b.y + 14 + 25 * i as i32;
        let color = if lamps && active == i {
            color
        } else {
            glass.sub
        };
        let colors = if !p.contrast && lamps && active == i {
            tray_colors(state, true)
        } else {
            IconColors(glass.card, color, color)
        };
        r.glyph(Bounds::new(x, y, 19, 19), state, colors);
        r.label(x + 23, y, 103, 18, 0, color, name, false);
    }
}

fn readings(r: &mut Renderer, b: Bounds, p: &Palette, o: &Overview<'_>) {
    let p_glass = glass(p);
    let col = (b.w - 8) / 2;
    for (i, m) in o.readings[..2].iter().enumerate() {
        let x = b.x + i as i32 * (col + 8);
        dial(r, Bounds::new(x, b.y, col, 160), p, &p_glass, m);
    }
    let y = b.y + 167;
    let row_h = (b.h - 171) / 4;
    r.block(b.x, y, b.w, row_h * 4 + 4, p_glass.line, 5);
    r.block(b.x + 1, y + 1, b.w - 2, row_h * 4 + 2, p_glass.card, 5);
    for (i, m) in o.readings[2..].iter().enumerate() {
        let at = y + 2 + i as i32 * row_h + (row_h - 22) / 2;
        let x = b.x + b.w / 3;
        let width = b.w / 3;
        r.label(
            b.x + 8,
            at,
            b.w / 3 - 12,
            22,
            0,
            p_glass.sub,
            m.label,
            false,
        );
        for tick in 0..=10 {
            r.block(x + tick * width / 10, at + 4, 1, 11, p_glass.line, 0);
        }
        let fill = m
            .fraction()
            .map_or(0, |n| (n.clamp(0., 1.) * width as f64).round() as i32);
        if fill > 0 {
            let color = m.tint(&p_glass);
            r.block(x, at + 9, fill, 3, color, 0);
            r.polygon(x + fill, at + 12, &[(-3, 5), (0, 0), (3, 5)], color);
        }
        let limit = if p.contrast { p.fg } else { rgb(0xe8452e) };
        r.block(x + width, at + 4, 1, 12, limit, 0);
        r.value(
            Bounds::new(x + width + 5, at, b.w / 3 - 13, 22),
            &p_glass,
            m,
            1,
            true,
        );
    }
}

fn point(angle: f64, rx: f64, ry: f64) -> (i32, i32) {
    (
        (angle.cos() * rx).round() as i32,
        -(angle.sin() * ry).round() as i32,
    )
}

fn angle(pct: f64) -> f64 {
    (155. - 130. * pct.clamp(0., 1.2) / 1.2).to_radians()
}

fn dial(r: &mut Renderer, b: Bounds, p: &Palette, glass: &Palette, m: &Reading) {
    r.block(b.x, b.y, b.w, b.h, glass.line, 5);
    r.block(b.x + 1, b.y + 1, b.w - 2, b.h - 2, glass.card, 4);
    let face = Bounds::new(b.x + 5, b.y + 5, b.w - 10, 107);
    let (paper, band1, band2, ink, warning) = if p.contrast {
        (p.bg, p.bg, p.bg, p.fg, p.fg)
    } else {
        (
            rgb(0xebc673),
            rgb(0xf5d88e),
            rgb(0xfbe6a8),
            rgb(0x17120d),
            rgb(0x9a1a14),
        )
    };
    let limit = m.limit.unwrap_or(0.);
    r.artwork(face, limit.to_bits() ^ 2, true, |r, b| {
        r.block(b.x, b.y, b.w, b.h, paper, 0);
        r.ellipse(Bounds::new(b.x - 11, b.y + 22, b.w + 22, 168), band1);
        r.ellipse(Bounds::new(b.x + 18, b.y + 43, b.w - 36, 133), band2);
        let (x, y) = (b.x + b.w / 2, b.y + 100);
        let (rx, ry) = ((b.w / 2 - 11) as f64, 77.);
        for tick in 0..=24 {
            let fraction = f64::from(tick) / 20.;
            let a = angle(fraction);
            let length = if tick % 4 == 0 { 10. } else { 5. };
            let color = if tick >= 20 { warning } else { ink };
            let (ox, oy) = point(a, rx, ry);
            let inner = point(a, rx - length, ry - length);
            r.stroke(x, y, &[(ox, oy), inner], color);
        }
        for i in 0..2 {
            let arc: [(i32, i32); 25] = std::array::from_fn(|tick| {
                point(angle(tick as f64 / 20.), rx + i as f64, ry + i as f64)
            });
            r.stroke(x, y, &arc, ink);
        }
        for i in 0..4 {
            let arc: [(i32, i32); 5] = std::array::from_fn(|tick| {
                point(angle(1. + tick as f64 / 20.), rx + i as f64, ry + i as f64)
            });
            r.stroke(x, y, &arc, warning);
        }
    });
    let (cx, cy) = (face.x + face.w / 2, face.y + 100);
    for tick in (0..=24).step_by(4) {
        let fraction = f64::from(tick) / 20.;
        let (dx, dy) = point(angle(fraction), (face.w / 2 - 29) as f64, 58.);
        r.formatted(
            cx + dx - 7,
            cy + dy - 7,
            24,
            15,
            4,
            if tick >= 20 { warning } else { ink },
            format_args!("{:.0}", limit * fraction),
            false,
        );
    }
    if let Some(fraction) = m.fraction() {
        let (x, y) = point(angle(fraction), (face.w / 2 - 20) as f64, 66.);
        r.polygon(cx, cy, &[(-3, 2), (x, y), (3, 2)], ink);
    }
    r.ellipse(Bounds::new(cx - 13, cy - 6, 26, 13), ink);
    r.label(
        b.x + 9,
        b.y + 117,
        b.w - 20,
        18,
        0,
        glass.sub,
        m.label,
        false,
    );
    r.value(
        Bounds::new(b.x + 9, b.y + 133, b.w / 2, 25),
        glass,
        m,
        2,
        false,
    );
    r.limit(
        Bounds::new(b.x + b.w / 2, b.y + 132, b.w / 2 - 8, 25),
        glass,
        m,
        true,
    );
}
