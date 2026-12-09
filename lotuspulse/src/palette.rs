use windows_sys::Win32::{
    Graphics::Gdi::{
        COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW,
        COLOR_WINDOWFRAME, COLOR_WINDOWTEXT, GetSysColor,
    },
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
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
    pub button_hover: u32,
    pub button_pressed: u32,
    pub selected_text: u32,
    pub contrast: bool,
}

pub const fn rgb(hex: u32) -> u32 {
    ((hex & 255) << 16) | (hex & 0xff00) | (hex >> 16)
}

impl Palette {
    pub const fn from_hex(colors: [u32; 12]) -> Self {
        let [
            bg,
            card,
            line,
            fg,
            sub,
            accent,
            warm,
            hot,
            tint,
            hover,
            pressed,
            selected,
        ] = colors;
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
            button_hover: rgb(hover),
            button_pressed: rgb(pressed),
            selected_text: rgb(selected),
            contrast: false,
        }
    }

    pub fn high_contrast() -> Option<Self> {
        let mut settings = HIGHCONTRASTW {
            cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
            ..Default::default()
        };
        let enabled = unsafe {
            SystemParametersInfoW(
                SPI_GETHIGHCONTRAST,
                settings.cbSize,
                std::ptr::from_mut(&mut settings).cast(),
                0,
            ) != 0
                && settings.dwFlags & HCF_HIGHCONTRASTON != 0
        };
        enabled.then(|| unsafe {
            let fg = GetSysColor(COLOR_WINDOWTEXT);
            let button = GetSysColor(COLOR_BTNFACE);
            let highlight = GetSysColor(COLOR_HIGHLIGHT);
            Self {
                bg: GetSysColor(COLOR_WINDOW),
                card: button,
                line: GetSysColor(COLOR_WINDOWFRAME),
                fg,
                sub: fg,
                accent: GetSysColor(COLOR_BTNTEXT),
                warm: fg,
                hot: fg,
                tint: button,
                button_hover: button,
                button_pressed: highlight,
                selected_text: GetSysColor(COLOR_HIGHLIGHTTEXT),
                contrast: true,
            }
        })
    }
}
