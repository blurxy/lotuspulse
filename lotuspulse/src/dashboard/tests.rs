use super::*;
use lotuspulse_core::SkinId;
use std::path::PathBuf;

#[test]
fn ink_overview_reuses_the_bitmap_and_skips_it_in_high_contrast() {
    let capture = std::env::var_os("LOTUSPULSE_INK_CAPTURE").map(PathBuf::from);
    let sample = capture.as_ref().map_or_else(Snapshot::default, |dir| {
        serde_json::from_slice(&std::fs::read(dir.join("sample.json")).unwrap()).unwrap()
    });
    let skin = crate::skins::get(SkinId::LotusInInk);
    let mut renderer = Renderer::new(96, skin);
    // The first two sizes match the installed window's client area. Exercise
    // the shorter layout at 200% as well.
    for (dpi, width, height) in [(96, 554, 627), (144, 833, 943), (192, 928, 1062)] {
        renderer.set_dpi(dpi);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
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
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null());
            let target = Artwork {
                dc,
                bitmap,
                original: SelectObject(dc, bitmap),
            };
            let left = renderer.px(renderer.logical(width) - 111);
            let top = renderer.px(27);
            let side = renderer.px(72);
            let paint = |r: &mut Renderer, p: &Palette| {
                r.paint(target.dc, (width, height), p, &sample, &Config::default());
            };
            let save_capture = |mode: &str| {
                if let Some(dir) = &capture {
                    GdiFlush();
                    let data = std::slice::from_raw_parts(
                        bits.cast::<u8>(),
                        (width * height * 4) as usize,
                    );
                    std::fs::write(
                        dir.join(format!("{mode}-{dpi}-{width}x{height}.bgra")),
                        data,
                    )
                    .unwrap();
                }
            };
            for (mode, palette) in ["light", "dark"].into_iter().zip(skin.palette) {
                renderer.clear_artwork();
                paint(&mut renderer, &palette);
                assert_eq!(renderer.artwork.len(), 1);
                let cached = renderer.artwork.values().next().unwrap().bitmap;
                paint(&mut renderer, &palette);
                assert_eq!(renderer.artwork.values().next().unwrap().bitmap, cached);
                assert_eq!(GetPixel(dc, left, top), palette.card);
                assert_ne!(GetPixel(dc, left + side / 2, top + side / 2), palette.card);
                save_capture(mode);
            }
            let contrast = Palette {
                contrast: true,
                ..Palette::from_hex([
                    0x202020, 0x202020, 0xffffff, 0xffffff, 0xffffff, 0xffffff, 0xffffff, 0xffffff,
                    0xffff00, 0x202020, 0xffff00, 0x202020,
                ])
            };
            renderer.clear_artwork();
            paint(&mut renderer, &contrast);
            assert!(renderer.artwork.is_empty());
            assert_eq!(GetPixel(dc, left + side / 2, top + side / 2), contrast.card);
            save_capture("contrast");
        }
    }
}

#[test]
fn gdi_resolves_every_skin_font() {
    let roles = [
        "button",
        "row",
        "label",
        "title",
        "caption",
        "number",
        "page title",
    ];
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        for (_, skin) in crate::skins::AVAILABLE {
            for dpi in [96, 144, 192] {
                let renderer = Renderer::new(dpi, skin);
                for ((role, spec), font) in roles.iter().zip(skin.fonts).zip(renderer.fonts) {
                    assert!(!font.is_null());
                    let original = SelectObject(dc, font);
                    assert!(!original.is_null());
                    let mut face = [0u16; 32];
                    let chars = GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr());
                    SelectObject(dc, original);
                    assert!(chars > 0);
                    let end = face.iter().position(|&ch| ch == 0).unwrap_or(face.len());
                    let actual = String::from_utf16(&face[..end]).unwrap();
                    assert_eq!(actual, spec.0, "{} {role} at {dpi} DPI", skin.name);
                }
            }
        }
        DeleteDC(dc);
    }
}

#[test]
fn fluent_grid_fills_the_client_at_each_dpi_including_high_contrast() {
    let capture = std::env::var_os("LOTUSPULSE_FLUENT_CAPTURE").map(PathBuf::from);
    let sample = capture.as_ref().map_or_else(Snapshot::default, |dir| {
        serde_json::from_slice(&std::fs::read(dir.join("sample.json")).unwrap()).unwrap()
    });
    let config = Config {
        skin: Some(SkinId::FluentSovereign),
        ..Config::default()
    };
    let skin = crate::skins::get(config.skin());
    let contrast = Palette {
        contrast: true,
        ..Palette::from_hex([
            0x000000, 0x000000, 0xffffff, 0xffffff, 0xffffff, 0xffffff, 0xffffff, 0xffffff,
            0x000000, 0x000000, 0xffff00, 0x000000,
        ])
    };
    for (dpi, width, height) in [
        (96, 554, 627),
        (120, 694, 784),
        (144, 833, 943),
        (192, 928, 1062),
    ] {
        let mut renderer = Renderer::new(dpi, skin);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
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
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null());
            let target = Artwork {
                dc,
                bitmap,
                original: SelectObject(dc, bitmap),
            };
            for (mode, palette) in [
                ("light", skin.palette[0]),
                ("dark", skin.palette[1]),
                ("contrast", contrast),
            ] {
                renderer.paint(target.dc, (width, height), &palette, &sample, &config);
                let y = renderer.px(renderer.logical(height) - 80);
                // Both footer cards reach the navigation area, separated by canvas.
                for x in [12, 22 + (renderer.logical(width) - 34) / 2] {
                    assert_eq!(
                        GetPixel(dc, renderer.px(x), y),
                        palette.line,
                        "{mode} {dpi} DPI"
                    );
                }
                assert_eq!(GetPixel(dc, width / 2, y), palette.bg);
                if let Some(dir) = &capture {
                    GdiFlush();
                    let data = std::slice::from_raw_parts(
                        bits.cast::<u8>(),
                        (width * height * 4) as usize,
                    );
                    std::fs::write(
                        dir.join(format!("{mode}-{dpi}-{width}x{height}.bgra")),
                        data,
                    )
                    .unwrap();
                }
            }
        }
    }
}
