mod fluent;
mod ink;
mod ledger;
mod needle;

use crate::{
    dashboard::{Bounds, Overview, Renderer},
    palette::Palette,
    tray::{Glyph, IconColors, TrayState},
};
use lotuspulse_core::SkinId;

pub struct Skin {
    pub name: &'static str,
    pub credit: &'static str,
    pub palette: [Palette; 2],
    pub fonts: [Font; 7],
    pub hero: Painter,
    pub readings: Painter,
    pub background: Option<fn(&mut Renderer, Bounds, &Palette)>,
    pub list_header: fn(&mut Renderer, Bounds, &Palette, &str),
    pub list_surface: fn(&Palette) -> Palette,
    pub row: Rows,
    pub keys: Keys,
    pub glyph: Glyph,
    pub tray_colors: fn(TrayState, bool) -> IconColors,
    pub crisp_tray: bool,
    pub toast_body: fn(&str, &str) -> String,
}

pub type Painter = fn(&mut Renderer, Bounds, &Palette, &Overview<'_>);

#[derive(Clone, Copy)]
pub struct Font(pub &'static str, pub i32, pub i32);

#[derive(Clone, Copy)]
pub struct Rows {
    pub radius: i32,
    pub border: bool,
    pub columns: bool,
    pub sockets: bool,
}

#[derive(Clone, Copy)]
pub struct Keys {
    pub radius: i32,
    pub active_fill: bool,
    pub bevel: bool,
}

pub const AVAILABLE: &[(SkinId, &Skin)] = &[
    (SkinId::LotusInInk, &ink::SKIN),
    (SkinId::FluentSovereign, &fluent::SKIN),
    (SkinId::PhosphorLedger, &ledger::SKIN),
    (SkinId::NeedleAndLamp, &needle::SKIN),
];

pub fn get(id: SkinId) -> &'static Skin {
    AVAILABLE
        .iter()
        .find(|(key, _)| *key == id)
        .map_or(&ink::SKIN, |(_, skin)| skin)
}
