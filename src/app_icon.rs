//! Rebuild the app artwork with `cargo test export_app_icon -- --ignored`.
//! Set BARROX_ICON_DIR to a staging directory to preview the files first.
use std::{fs, os::windows::ffi::OsStrExt, path::Path, ptr::null_mut};
use windows_sys::{core::GUID, Win32::Graphics::GdiPlus as gd};

const SIZES: [u16; 10] = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256];

fn capsule(x: f32, y: f32, a: (f32, f32), b: (f32, f32), r: f32) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let (u, v) = (x - a.0, y - a.1);
    let t = ((u * dx + v * dy) / (dx * dx + dy * dy)).clamp(0., 1.);
    (u - t * dx).powi(2) + (v - t * dy).powi(2) <= r * r
}

// One 512-unit design for all sizes. None denotes transparent canvas.
fn shade(x: f32, y: f32, stroke: f32) -> Option<f32> {
    let u = (x - 256.).abs();
    if (u / 244.).powi(4) + ((y - 256.) / 244.).powi(4) > 1. {
        return None;
    }
    let gray = (107. - (x + y) * 0.116).max(6.);
    let dy = y - 304.;
    if y < 340. {
        let dome = if dy <= 0. {
            u * u + dy * dy <= 96. * 96.
        } else {
            (u - 87.).max(0.).powi(2) + dy * dy <= 81.
        };
        if dome
            || capsule(u, y, (0., 101.), (0., 137.), stroke)
            || capsule(u, y, (90., 168.), (111., 141.), stroke)
            || capsule(u, y, (140., 258.), (175., 250.), stroke)
        {
            return Some(255.);
        }
    } else {
        let d = (x - 319.).powi(2) + (y - 396.).powi(2);
        if d <= 38. * 38. {
            return Some(if d <= 14. * 14. { gray } else { 255. });
        }
        if capsule(x, y, (108., 396.), (404., 396.), stroke) {
            return Some(if x < 319. { 255. } else { 148. });
        }
    }
    Some(gray)
}

fn render(side: u16) -> Vec<u32> {
    let mut pixels = Vec::with_capacity(side as usize * side as usize);
    let step = 512. / side as f32;
    let stroke = (step / 2.).max(12.);
    let n = if side <= 64 { 16 } else { 8 };
    for y in 0..side {
        for x in 0..side {
            let (mut sum, mut count) = (0., 0);
            for j in 0..n {
                for i in 0..n {
                    let px = (x as f32 + (i as f32 + 0.5) / n as f32) * step;
                    let py = (y as f32 + (j as f32 + 0.5) / n as f32) * step;
                    if let Some(value) = shade(px, py, stroke) {
                        sum += value;
                        count += 1;
                    }
                }
            }
            let alpha = (count * 255 + n * n / 2) / (n * n);
            let gray = (sum / count.max(1) as f32).round() as u32;
            pixels.push((alpha << 24) | gray * 0x010101);
        }
    }
    pixels
}

unsafe fn write_png(path: &Path, side: u16) {
    let mut pixels = render(side);
    let mut image = null_mut();
    let n = i32::from(side);
    const ARGB32: i32 = 0x0026200a;
    assert_eq!(
        gd::GdipCreateBitmapFromScan0(n, n, n * 4, ARGB32, pixels.as_mut_ptr().cast(), &mut image),
        gd::Ok
    );
    let file: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let png = GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
    let status = gd::GdipSaveImageToFile(image.cast(), file.as_ptr(), &png, std::ptr::null());
    gd::GdipDisposeImage(image.cast());
    assert_eq!(status, gd::Ok);
}

#[test]
#[ignore = "writes PNG and ICO artwork"]
fn export_app_icon() {
    let out = std::env::var_os("BARROX_ICON_DIR").unwrap_or_else(|| "assets".into());
    let out = Path::new(&out);
    let scratch = std::env::temp_dir().join(format!("barrox-icon-{}.png", std::process::id()));
    let mut ico = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    ico.resize(6 + SIZES.len() * 16, 0);
    unsafe {
        let mut token = 0;
        let start = gd::GdiplusStartupInput {
            GdiplusVersion: 1,
            ..Default::default()
        };
        assert_eq!(gd::GdiplusStartup(&mut token, &start, null_mut()), gd::Ok);
        for (i, side) in SIZES.into_iter().enumerate() {
            write_png(&scratch, side);
            let bytes = fs::read(&scratch).unwrap();
            let offset = ico.len() as u32;
            let base = 6 + 16 * i;
            ico[base..base + 8].copy_from_slice(&[side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
            ico[base + 8..base + 12].copy_from_slice(&(bytes.len() as u32).to_le_bytes());
            ico[base + 12..base + 16].copy_from_slice(&offset.to_le_bytes());
            ico.extend(bytes);
        }
        fs::remove_file(scratch).unwrap();
        write_png(&out.join("Barrox.png"), 512);
        gd::GdiplusShutdown(token);
    }
    fs::write(out.join("Barrox.ico"), ico).unwrap();
}
