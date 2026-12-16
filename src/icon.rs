//! One vector sun for the brightness menu and the monochrome tray icon.
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::GdiPlus as gd;

pub(super) const MENU_STROKE: f32 = 1.65;
const TRAY_STROKE: f32 = 2.;
const RING: f32 = 3.65;
const INNER: f32 = 6.85;
const OUTER: f32 = 8.;

pub(super) unsafe fn draw_sun(
    g: *mut gd::GpGraphics,
    x: f32,
    y: f32,
    scale: f32,
    stroke: f32,
    color: u32,
) -> bool {
    let mut pen = null_mut();
    if gd::GdipCreatePen1(color, stroke, gd::UnitWorld, &mut pen) != gd::Ok {
        return false;
    }
    gd::GdipSetPenLineCap197819(pen, gd::LineCapRound, gd::LineCapRound, gd::DashCapRound);
    let r = RING * scale;
    let mut ok = gd::GdipDrawEllipse(g, pen, x - r, y - r, 2. * r, 2. * r) == gd::Ok;
    for i in 0..8 {
        let (a, b) = (i as f32 * std::f32::consts::FRAC_PI_4).sin_cos();
        let (dx, dy) = (a * scale, b * scale);
        ok &= gd::GdipDrawLine(
            g,
            pen,
            x + dx * INNER,
            y + dy * INNER,
            x + dx * OUTER,
            y + dy * OUTER,
        ) == gd::Ok;
    }
    gd::GdipDeletePen(pen);
    ok
}

// Render directly into the premultiplied BGRA tray bitmap.
pub(super) unsafe fn paint_tray(bits: *mut u8, side: i32, light: bool) -> bool {
    let mut image = null_mut();
    if bits.is_null()
        || gd::GdipCreateBitmapFromScan0(
            side,
            side,
            side * 4,
            super::paint::PARGB32,
            bits,
            &mut image,
        ) != gd::Ok
    {
        return false;
    }
    let mut g = null_mut();
    let mut ok = false;
    if gd::GdipGetImageGraphicsContext(image.cast(), &mut g) == gd::Ok {
        gd::GdipGraphicsClear(g, 0);
        gd::GdipSetPageUnit(g, gd::UnitPixel);
        gd::GdipSetPixelOffsetMode(g, gd::PixelOffsetModeHalf);
        if gd::GdipSetSmoothingMode(g, gd::SmoothingModeAntiAlias8x8) != gd::Ok {
            gd::GdipSetSmoothingMode(g, gd::SmoothingModeAntiAlias);
        }
        let center = side as f32 / 2.;
        // Explorer displays the 32px bitmap at 16px at 100% DPI.
        let stroke = TRAY_STROKE * side as f32 / 16.;
        let scale = (center - stroke / 2.) / OUTER;
        ok = draw_sun(
            g,
            center,
            center,
            scale,
            stroke,
            if light { 0xff181818 } else { 0xffffffff },
        );
        gd::GdipFlush(g, gd::FlushIntentionSync);
        gd::GdipDeleteGraphics(g);
    }
    gd::GdipDisposeImage(image.cast());
    ok
}

#[test]
fn tray_sun_has_a_clear_center_and_antialiased_rays() {
    unsafe {
        let mut token = 0;
        let start = gd::GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        assert_eq!(gd::GdiplusStartup(&mut token, &start, null_mut()), gd::Ok);
        for side in [16, 20, 24, 32, 48, 64] {
            let mut white = vec![0u32; side * side];
            let mut black = white.clone();
            assert!(paint_tray(white.as_mut_ptr().cast(), side as i32, false));
            assert!(paint_tray(black.as_mut_ptr().cast(), side as i32, true));
            assert_eq!(white[side / 2 * side + side / 2], 0);
            assert!(white[..side * 2].iter().any(|p| p >> 24 > 0));
            assert!(white.iter().any(|p| (1..255).contains(&(p >> 24))));
            for (a, b) in white.iter().zip(&black) {
                assert_eq!(a >> 24, b >> 24);
                assert!(a & 255 >= b & 255);
            }
        }
        gd::GdiplusShutdown(token);
    }
}
