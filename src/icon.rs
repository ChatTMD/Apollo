//! 托盘与菜单共用的图标和亮度数字。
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

pub(super) unsafe fn draw_tray(g: *mut gd::GpGraphics, x: f32, y: f32, color: u32) {
    let mut pen = null_mut();
    if gd::GdipCreatePen1(color, MENU_STROKE, gd::UnitWorld, &mut pen) != gd::Ok {
        return;
    }
    gd::GdipSetPenLineCap197819(pen, gd::LineCapRound, gd::LineCapRound, gd::DashCapRound);
    let mut path = null_mut();
    if gd::GdipCreatePath(gd::FillModeAlternate, &mut path) == gd::Ok {
        for (dx, dy, angle) in [
            (-7.5, -6., 180.),
            (2.5, -6., 270.),
            (2.5, 1., 0.),
            (-7.5, 1., 90.),
        ] {
            gd::GdipAddPathArc(path, x + dx, y + dy, 5., 5., angle, 90.);
        }
        gd::GdipClosePathFigure(path);
        gd::GdipDrawPath(g, pen, path);
        gd::GdipDeletePath(path);
    }
    gd::GdipDrawLine(g, pen, x - 3., y + 1.5, x, y - 1.5);
    gd::GdipDrawLine(g, pen, x, y - 1.5, x + 3., y + 1.5);
    gd::GdipDeletePen(pen);
}

pub(super) unsafe fn draw_hash(g: *mut gd::GpGraphics, x: f32, y: f32, color: u32) {
    let mut pen = null_mut();
    if gd::GdipCreatePen1(color, 1.45, gd::UnitWorld, &mut pen) != gd::Ok {
        return;
    }
    gd::GdipSetPenLineCap197819(pen, gd::LineCapRound, gd::LineCapRound, gd::DashCapRound);
    for offset in [-2.3, 2.3] {
        gd::GdipDrawLine(g, pen, x + offset + 1., y - 5.8, x + offset - 1., y + 5.8);
        gd::GdipDrawLine(g, pen, x - 5.5, y + offset, x + 5.5, y + offset);
    }
    gd::GdipDeletePen(pen);
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TrayContent {
    #[default]
    Sun,
    Number(Option<u8>),
}

// Rounded strokes in a 16-unit square. Keep the same baseline and spacing
// for every two-digit level, including values with a narrow 1.
unsafe fn draw_level(g: *mut gd::GpGraphics, level: Option<u8>, unit: f32, color: u32) -> bool {
    let mut pen = null_mut();
    let stroke = if level == Some(100) { 1.55 } else { 1.9 };
    if gd::GdipCreatePen1(color, stroke * unit, gd::UnitWorld, &mut pen) != gd::Ok {
        return false;
    }
    gd::GdipSetPenLineCap197819(pen, gd::LineCapRound, gd::LineCapRound, gd::DashCapRound);
    let digit = |n: u8, x: f32, width: f32| {
        let px = |v: f32| (x + v * width / 5.) * unit;
        let py = |v: f32| (3. + v) * unit;
        let line = |a, b, c, d| gd::GdipDrawLine(g, pen, px(a), py(b), px(c), py(d)) == gd::Ok;
        let curve = |a, b, c, d, e, f, h, i| {
            gd::GdipDrawBezier(
                g,
                pen,
                px(a),
                py(b),
                px(c),
                py(d),
                px(e),
                py(f),
                px(h),
                py(i),
            ) == gd::Ok
        };
        let oval = |top: f32, height: f32| {
            gd::GdipDrawEllipse(g, pen, px(0.), py(top), width * unit, height * unit) == gd::Ok
        };
        match n {
            0 => {
                curve(0., 5., 0., 1.8, 0.5, 0., 2.5, 0.)
                    && curve(2.5, 0., 4.5, 0., 5., 1.8, 5., 5.)
                    && curve(5., 5., 5., 8.2, 4.5, 10., 2.5, 10.)
                    && curve(2.5, 10., 0.5, 10., 0., 8.2, 0., 5.)
            }
            1 => line(0.6, 1.7, 2.7, 0.) && line(2.7, 0., 2.7, 10.),
            2 => {
                curve(0., 1.6, 0.9, -1., 5., -0.5, 5., 2.5)
                    && curve(5., 2.5, 5., 5.3, 0., 7.4, 0., 10.)
                    && line(0., 10., 5., 10.)
            }
            3 => {
                curve(0., 0.9, 1.7, -0.9, 4.8, 0., 4.8, 2.4)
                    && curve(4.8, 2.4, 4.8, 4., 3.7, 4.8, 1.8, 4.8)
                    && curve(1.8, 4.8, 4.1, 4.8, 5., 5.8, 5., 7.4)
                    && curve(5., 7.4, 5., 10., 1.8, 10.8, 0., 9.1)
            }
            4 => line(3.9, 10., 3.9, 0.) && line(3.9, 0., -0.1, 6.8) && line(-0.1, 6.8, 5.2, 6.8),
            5 => {
                line(4.7, 0., 0.6, 0.)
                    && line(0.6, 0., 0.3, 4.5)
                    && curve(0.3, 4.5, 2.7, 3.3, 5., 4.3, 5., 7.)
                    && curve(5., 7., 5., 10., 2., 10.8, 0., 9.2)
            }
            6 => curve(4.1, 0., 1.4, 1.2, 0., 4., 0., 7.) && oval(4.3, 5.7),
            7 => line(0., 0., 5., 0.) && curve(5., 0., 3.2, 3.5, 1.6, 7., 1.3, 10.),
            8 => oval(0., 4.8) && oval(4.8, 5.2),
            9 => oval(0., 5.7) && curve(5., 3., 5., 6., 3.6, 8.8, 0.9, 10.),
            _ => false,
        }
    };
    let ok = match level {
        None => gd::GdipDrawLine(g, pen, 4. * unit, 8. * unit, 12. * unit, 8. * unit) == gd::Ok,
        Some(100) => digit(1, -0.2, 4.) && digit(0, 4.9, 3.7) && digit(0, 11.35, 3.7),
        Some(n @ 0..=9) => digit(n, 4.85, 6.3),
        Some(n) => digit(n / 10, 1.2, 5.1) && digit(n % 10, 9.7, 5.1),
    };
    gd::GdipDeletePen(pen);
    ok
}

// Render directly into the premultiplied BGRA tray bitmap.
pub(super) unsafe fn paint_tray(
    bits: *mut u8,
    side: i32,
    light: bool,
    content: TrayContent,
) -> bool {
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
        let unit = side as f32 / 16.;
        let color = if light { 0xff181818 } else { 0xffffffff };
        ok = match content {
            TrayContent::Sun => {
                let center = side as f32 / 2.;
                let stroke = TRAY_STROKE * unit;
                let scale = (center - stroke / 2.) / OUTER;
                draw_sun(g, center, center, scale, stroke, color)
            }
            TrayContent::Number(level) => draw_level(g, level, unit, color),
        };
        gd::GdipFlush(g, gd::FlushIntentionSync);
        gd::GdipDeleteGraphics(g);
    }
    gd::GdipDisposeImage(image.cast());
    ok
}

#[test]
fn rounded_tray_levels_are_distinct_and_fit_the_icon() {
    unsafe {
        let mut token = 0;
        let start = gd::GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        assert_eq!(gd::GdiplusStartup(&mut token, &start, null_mut()), gd::Ok);
        for side in [16, 32] {
            for light in [false, true] {
                let mut icons = std::collections::HashSet::new();
                for value in 0..=100 {
                    let mut pixels = vec![0u32; side * side];
                    assert!(paint_tray(
                        pixels.as_mut_ptr().cast(),
                        side as i32,
                        light,
                        TrayContent::Number(Some(value))
                    ));
                    let ink = |row: &[u32]| row.iter().any(|p| p >> 24 >= 128);
                    assert!(ink(&pixels));
                    assert!(!ink(&pixels[..side]) && !ink(&pixels[side * (side - 1)..]));
                    assert!(pixels.iter().any(|p| (1..255).contains(&(p >> 24))));
                    assert!(icons.insert(pixels), "duplicate icon for {value}");
                }
            }
        }
        gd::GdiplusShutdown(token);
    }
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
            assert!(paint_tray(
                white.as_mut_ptr().cast(),
                side as i32,
                false,
                TrayContent::Sun
            ));
            assert!(paint_tray(
                black.as_mut_ptr().cast(),
                side as i32,
                true,
                TrayContent::Sun
            ));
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
