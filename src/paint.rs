//! 在透明画布上绘制面板和菜单，控件与阴影共用同一套浮点坐标。
use super::*;
use windows_sys::Win32::Graphics::GdiPlus as gd;

pub(super) const PARGB32: i32 = 0x000e200b;

fn mix_color(from: u32, to: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let a = ((from >> shift) & 255) as f32;
        let b = ((to >> shift) & 255) as f32;
        ((a + (b - a) * t).round() as u32) << shift
    };
    channel(24) | channel(16) | channel(8) | channel(0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Palette {
    panel: u32,
    border: u32,
    text: u32,
    secondary: u32,
    caption: u32,
    accent: u32,
    warning: u32,
    exit: u32,
    overlay: u32,
    switch_off: u32,
    selection: u32,
}
impl Palette {
    const DARK: Self = Self {
        panel: 0xff202020,
        border: 0xff393939,
        text: 0xfffafafa,
        secondary: 0xffc5c5c5,
        caption: 0xffeeeeee,
        accent: 0xff2681dc,
        warning: 0xffffaaa1,
        exit: 0xffff7070,
        overlay: 0xffffff,
        switch_off: 0xff575757,
        selection: 0xff414141,
    };
    const LIGHT: Self = Self {
        panel: 0xfff3f3f3,
        border: 0xffd6d6d6,
        text: 0xff1b1b1b,
        secondary: 0xff515151,
        caption: 0xff323232,
        accent: 0xff0067c0,
        warning: 0xffb42318,
        exit: 0xffc4272d,
        overlay: 0,
        switch_off: 0xff818181,
        selection: 0xffffffff,
    };
    fn transition(t: f32) -> Self {
        if t <= 0. {
            return Self::DARK;
        }
        if t >= 1. {
            return Self::LIGHT;
        }
        let (a, b) = (Self::DARK, Self::LIGHT);
        // Move foregrounds through mid-grey faster to limit low-contrast frames.
        let u = ((t - 0.24) / 0.52).clamp(0., 1.);
        let ink = u * u * (3. - 2. * u);
        Self {
            panel: mix_color(a.panel, b.panel, t),
            border: mix_color(a.border, b.border, t),
            text: mix_color(a.text, b.text, ink),
            secondary: mix_color(a.secondary, b.secondary, ink),
            caption: mix_color(a.caption, b.caption, ink),
            accent: mix_color(a.accent, b.accent, t),
            warning: mix_color(a.warning, b.warning, ink),
            exit: mix_color(a.exit, b.exit, ink),
            overlay: mix_color(a.overlay, b.overlay, t),
            switch_off: mix_color(a.switch_off, b.switch_off, t),
            selection: mix_color(a.selection, b.selection, t),
        }
    }

    fn menu_ink(self, row: usize) -> u32 {
        if row == MENU_EXIT {
            self.exit
        } else {
            self.text
        }
    }

    fn wash(self, alpha: u32) -> u32 {
        (alpha << 24) | self.overlay
    }
}

// The same text can be drawn with different weights and widths in the
// dropdown and the selected value. Measure each layout independently.
#[derive(PartialEq, Eq, Hash)]
struct TextLayout {
    text: String,
    width: i32,
    em: i32,
    bold: bool,
    align: gd::StringAlignment,
}

pub(super) struct Surface {
    pub dc: HDC,
    palette: Palette,
    ink_centers: RefCell<std::collections::HashMap<TextLayout, f32>>,
    pub size: SIZE,
    dib: HBITMAP,
    original: HGDIOBJ,
    image: *mut gd::GpBitmap,
    g: *mut gd::GpGraphics,
    opacity: std::cell::Cell<f32>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.g.is_null() {
                gd::GdipDeleteGraphics(self.g);
            }
            if !self.image.is_null() {
                gd::GdipDisposeImage(self.image.cast());
            }
            if !self.original.is_null() {
                SelectObject(self.dc, self.original);
            }
            DeleteObject(self.dib);
            DeleteDC(self.dc);
        }
    }
}

impl Surface {
    pub unsafe fn new(width: i32, height: i32, logical_height: i32) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = null_mut();
        let mut s = Self {
            palette: Palette::DARK,
            ink_centers: RefCell::default(),
            dc: CreateCompatibleDC(null_mut()),
            size: SIZE {
                cx: width,
                cy: height,
            },
            dib: CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0),
            original: null_mut(),
            image: null_mut(),
            g: null_mut(),
            opacity: std::cell::Cell::new(1.),
        };
        if s.dc.is_null() || s.dib.is_null() || bits.is_null() {
            return None;
        }
        s.original = SelectObject(s.dc, s.dib);
        if s.original.is_null()
            || gd::GdipCreateBitmapFromScan0(
                width,
                height,
                width * 4,
                PARGB32,
                bits.cast(),
                &mut s.image,
            ) != gd::Ok
            || gd::GdipGetImageGraphicsContext(s.image.cast(), &mut s.g) != gd::Ok
        {
            return None;
        }
        gd::GdipSetPageUnit(s.g, gd::UnitPixel);
        gd::GdipScaleWorldTransform(
            s.g,
            width as f32 / WINDOW_WIDTH as f32,
            height as f32 / logical_height as f32,
            gd::MatrixOrderAppend,
        );
        gd::GdipTranslateWorldTransform(
            s.g,
            SHADOW_PAD as f32,
            SHADOW_PAD as f32,
            gd::MatrixOrderPrepend,
        );
        if gd::GdipSetSmoothingMode(s.g, gd::SmoothingModeAntiAlias8x8) != gd::Ok {
            gd::GdipSetSmoothingMode(s.g, gd::SmoothingModeAntiAlias);
        }
        gd::GdipSetPixelOffsetMode(s.g, gd::PixelOffsetModeHalf);
        gd::GdipSetTextRenderingHint(s.g, gd::TextRenderingHintAntiAliasGridFit);
        Some(s)
    }

    fn tint(&self, color: u32) -> u32 {
        let alpha = ((color >> 24) as f32 * self.opacity.get()).round() as u32;
        (color & 0xffffff) | (alpha << 24)
    }

    // Compose opacity and scaling in logical pixels, retaining the DPI transform.
    unsafe fn layer(&self, alpha: f32, scale: f32, y: f32, draw: impl FnOnce()) {
        if alpha <= 0. {
            return;
        }
        let mut saved = 0;
        if gd::GdipSaveGraphics(self.g, &mut saved) != gd::Ok {
            return;
        }
        let old = self.opacity.get();
        self.opacity.set(old * alpha.min(1.));
        if scale != 1. {
            gd::GdipTranslateWorldTransform(
                self.g,
                114. * (1. - scale),
                y * (1. - scale),
                gd::MatrixOrderPrepend,
            );
            gd::GdipScaleWorldTransform(self.g, scale, scale, gd::MatrixOrderPrepend);
        }
        draw();
        self.opacity.set(old);
        gd::GdipRestoreGraphics(self.g, saved);
    }

    unsafe fn fill(&self, color: u32, draw: impl FnOnce(*mut gd::GpBrush)) {
        let mut brush = null_mut();
        if gd::GdipCreateSolidFill(self.tint(color), &mut brush) == gd::Ok {
            draw(brush.cast());
            gd::GdipDeleteBrush(brush.cast());
        }
    }

    unsafe fn rounded(&self, x: f32, y: f32, w: f32, h: f32, r: f32, brush: *mut gd::GpBrush) {
        let mut path = null_mut();
        if gd::GdipCreatePath(gd::FillModeAlternate, &mut path) != gd::Ok {
            return;
        }
        let d = r * 2.;
        for (left, top, angle) in [
            (x, y, 180.),
            (x + w - d, y, 270.),
            (x + w - d, y + h - d, 0.),
            (x, y + h - d, 90.),
        ] {
            gd::GdipAddPathArc(path, left, top, d, d, angle, 90.);
        }
        gd::GdipClosePathFigure(path);
        gd::GdipFillPath(self.g, brush, path);
        gd::GdipDeletePath(path);
    }

    unsafe fn block(&self, x: f32, y: f32, w: f32, h: f32, r: f32, color: u32) {
        self.fill(color, |brush| self.rounded(x, y, w, h, r, brush));
    }

    unsafe fn disc(&self, x: f32, y: f32, r: f32, color: u32) {
        self.fill(color, |b| {
            gd::GdipFillEllipse(self.g, b, x - r, y - r, 2. * r, 2. * r);
        });
    }

    unsafe fn label(
        &self,
        label: &str,
        cx: f32,
        cy: f32,
        w: f32,
        size: f32,
        bold: bool,
        color: u32,
    ) {
        self.text(
            label,
            cx - w / 2.,
            cy,
            w,
            size,
            bold,
            color,
            gd::StringAlignmentCenter,
        );
    }
    // Measure ink once per string and DPI. GDI+ centers the font's line box,
    // whose extra space differs between Microsoft YaHei UI and Segoe UI.
    unsafe fn ink_center(layout: &TextLayout) -> f32 {
        let TextLayout {
            ref text,
            width,
            em,
            bold,
            align,
        } = *layout;
        let height = em * 2;
        let mut pixels = vec![0u32; (width * height) as usize];
        let mut image = null_mut();
        if gd::GdipCreateBitmapFromScan0(
            width,
            height,
            width * 4,
            PARGB32,
            pixels.as_mut_ptr().cast(),
            &mut image,
        ) != gd::Ok
        {
            return em as f32;
        }
        let mut g = null_mut();
        if gd::GdipGetImageGraphicsContext(image.cast(), &mut g) == gd::Ok {
            gd::GdipSetPageUnit(g, gd::UnitPixel);
            gd::GdipSetPixelOffsetMode(g, gd::PixelOffsetModeNone);
            gd::GdipSetTextRenderingHint(g, gd::TextRenderingHintAntiAliasGridFit);
            Self::draw_text(
                g,
                text,
                0.,
                em as f32,
                width as f32,
                em as f32,
                bold,
                0xffffffff,
                align,
            );
            gd::GdipDeleteGraphics(g);
        }
        gd::GdipDisposeImage(image.cast());
        let rows = pixels.chunks_exact(width as usize);
        let ink = |line: &[u32]| line.iter().any(|p| p >> 24 >= 32);
        match (rows.clone().position(ink), rows.rev().position(ink)) {
            (Some(top), Some(bottom)) => (top + height as usize - bottom) as f32 / 2.,
            _ => em as f32,
        }
    }

    // Horizontal alignment stays independent from the visible vertical center.
    unsafe fn text(
        &self,
        text: &str,
        left: f32,
        cy: f32,
        width: f32,
        size: f32,
        bold: bool,
        color: u32,
        align: gd::StringAlignment,
    ) {
        let mut bounds = [
            gd::PointF { X: left, Y: cy },
            gd::PointF {
                X: left + width,
                Y: cy + size,
            },
        ];
        if gd::GdipTransformPoints(
            self.g,
            gd::CoordinateSpaceDevice,
            gd::CoordinateSpaceWorld,
            bounds.as_mut_ptr(),
            2,
        ) != gd::Ok
        {
            return;
        }
        let em = (bounds[1].Y - bounds[0].Y).round().max(1.) as i32;
        let width = (bounds[1].X - bounds[0].X).round().max(1.) as i32;
        let layout = TextLayout {
            text: text.to_owned(),
            width,
            em,
            bold,
            align,
        };
        let center = *self
            .ink_centers
            .borrow_mut()
            .entry(layout)
            .or_insert_with_key(|key| Self::ink_center(key));
        let mut saved = 0;
        if gd::GdipSaveGraphics(self.g, &mut saved) != gd::Ok {
            return;
        }
        gd::GdipResetWorldTransform(self.g);
        gd::GdipSetPixelOffsetMode(self.g, gd::PixelOffsetModeNone);
        Self::draw_text(
            self.g,
            text,
            bounds[0].X.round(),
            (bounds[0].Y - center).round() + em as f32,
            width as f32,
            em as f32,
            bold,
            self.tint(color),
            align,
        );
        gd::GdipRestoreGraphics(self.g, saved);
    }

    unsafe fn draw_text(
        g: *mut gd::GpGraphics,
        label: &str,
        left: f32,
        cy: f32,
        w: f32,
        size: f32,
        bold: bool,
        color: u32,
        align: gd::StringAlignment,
    ) {
        // Lower gamma gives antialiased edges a little more coverage at small
        // sizes. Use the same setting for measurement and drawing. The caller
        // restores the graphics state before drawing the next label.
        if !bold {
            gd::GdipSetTextContrast(g, 0);
        }
        let name = if label.is_ascii() {
            w!("Segoe UI")
        } else {
            w!("Microsoft YaHei UI")
        };
        let mut family = null_mut();
        if gd::GdipCreateFontFamilyFromName(name, null_mut(), &mut family) != gd::Ok
            && gd::GdipCreateFontFamilyFromName(w!("Segoe UI"), null_mut(), &mut family) != gd::Ok
        {
            return;
        }
        let mut font = null_mut();
        let mut fmt = null_mut();
        let style = if bold {
            gd::FontStyleBold
        } else {
            gd::FontStyleRegular
        };
        if gd::GdipCreateFont(family, size, style, gd::UnitPixel, &mut font) == gd::Ok {
            if gd::GdipCreateStringFormat(gd::StringFormatFlagsNoWrap, 0, &mut fmt) == gd::Ok {
                gd::GdipSetStringFormatAlign(fmt, align);
                gd::GdipSetStringFormatLineAlign(fmt, gd::StringAlignmentCenter);
                gd::GdipSetStringFormatTrimming(fmt, gd::StringTrimmingEllipsisCharacter);
                let rect = gd::RectF {
                    X: left,
                    Y: cy - size,
                    Width: w,
                    Height: 2. * size,
                };
                let text: Vec<u16> = label.encode_utf16().collect();
                let mut brush = null_mut();
                if gd::GdipCreateSolidFill(color, &mut brush) == gd::Ok {
                    gd::GdipDrawString(
                        g,
                        text.as_ptr(),
                        text.len() as i32,
                        font,
                        &rect,
                        fmt,
                        brush.cast(),
                    );
                    gd::GdipDeleteBrush(brush.cast());
                }
                gd::GdipDeleteStringFormat(fmt);
            }
            gd::GdipDeleteFont(font);
        }
        gd::GdipDeleteFontFamily(family);
    }

    unsafe fn button(&self, hit: Hit, x: f32, y: f32, size: f32, fade: f32) {
        let step = matches!(hit, Hit::Plus | Hit::Minus);
        let scale = 1. - 0.14 * (fade - 1.).max(0.);
        let side = (if step { size - 6. } else { size }) * scale;
        let alpha = fade.min(1.) * 20.;
        self.block(
            x - side / 2.,
            y - side / 2.,
            side,
            side,
            if step { side / 2. } else { 9. },
            self.palette.wash(alpha as u32),
        );
        let mut pen = null_mut();
        let color = if let Hit::MenuItem(row) = hit {
            self.palette.menu_ink(row)
        } else if step || fade > 0.1 {
            self.palette.text
        } else {
            self.palette.secondary
        };
        if hit == Hit::MenuItem(0) {
            icon::draw_sun(
                self.g,
                x,
                y,
                scale,
                icon::MENU_STROKE * scale,
                self.tint(color),
            );
            return;
        }
        if gd::GdipCreatePen1(
            self.tint(color),
            if step { 1.95 } else { 1.65 },
            gd::UnitWorld,
            &mut pen,
        ) != gd::Ok
        {
            return;
        }
        gd::GdipSetPenLineCap197819(pen, gd::LineCapRound, gd::LineCapRound, gd::DashCapRound);
        let line = |a: f32, b: f32, c: f32, d: f32| {
            gd::GdipDrawLine(
                self.g,
                pen,
                x + scale * a,
                y + scale * b,
                x + scale * c,
                y + scale * d,
            );
        };
        match hit {
            Hit::Minus | Hit::Plus => {
                line(-6., 0., 6., 0.);
                if hit == Hit::Plus {
                    line(0., -6., 0., 6.);
                }
            }
            Hit::MenuItem(1) => {
                gd::GdipDrawArc(self.g, pen, x - 6.5, y - 6.5, 13., 13., -50., 280.);
                line(0., -8., 0., -1.);
            }
            Hit::MenuItem(MENU_UPDATE) => {
                let radius = 7.7 * scale;
                gd::GdipDrawEllipse(
                    self.g,
                    pen,
                    x - radius,
                    y - radius,
                    radius * 2.,
                    radius * 2.,
                );
                line(0., 3.6, 0., -3.6);
                line(-3., -0.6, 0., -3.6);
                line(0., -3.6, 3., -0.6);
            }
            Hit::MenuItem(MENU_EXIT) => {
                line(-1., -6., -6., -6.);
                line(-6., -6., -6., 6.);
                line(-6., 6., -1., 6.);
                line(-1., 0., 7., 0.);
                line(3., -4., 7., 0.);
                line(3., 4., 7., 0.);
            }
            Hit::Rate => {
                line(-4., -2., 0., 2.);
                line(0., 2., 4., -2.);
            }
            Hit::Previous | Hit::Next => {
                let d = if hit == Hit::Previous { 2.25 } else { -2.25 };
                line(d, -4.5, -d, 0.);
                line(-d, 0., d, 4.5);
            }
            _ => {}
        }
        gd::GdipDeletePen(pen);
    }

    unsafe fn slider(&self, p: &Panel, brightness: f32) {
        let x = WIDTH as f32 / 2.;
        let start = TOP as f32;
        let end = BOTTOM as f32;
        let y = thumb_at(brightness);
        const OUTER: f32 = 24.;
        const STROKE: f32 = 2.;
        let inner = OUTER - STROKE;
        self.block(
            x - OUTER,
            start - OUTER,
            2. * OUTER,
            end - start + 2. * OUTER,
            OUTER,
            self.palette.wash(0x48),
        );
        let mut brush = null_mut();
        if gd::GdipCreateLineBrush(
            &gd::PointF {
                X: x,
                Y: start - inner,
            },
            &gd::PointF {
                X: x,
                Y: end + inner,
            },
            self.tint(0xffffffff),
            self.tint(0xff000000),
            gd::WrapModeTileFlipXY,
            &mut brush,
        ) == gd::Ok
        {
            let colors = [0xffffffff, 0xffffffff, 0xff000000, 0xff000000].map(|c| self.tint(c));
            let edge = inner / (end - start + 2. * inner);
            let stops = [0., edge, 1. - edge, 1.];
            gd::GdipSetLinePresetBlend(brush, colors.as_ptr(), stops.as_ptr(), 4);
            self.rounded(
                x - inner,
                start - inner,
                2. * inner,
                end - start + 2. * inner,
                inner,
                brush.cast(),
            );
            gd::GdipDeleteBrush(brush.cast());
        }
        // Same centered accent disc and 1.08/1.04 hover/press scales as the
        // parameter slider. Its full radius stays within the track endpoints.
        let r = 13. * (1. + 0.08 * p.emphasis.value());
        for i in 1..=5 {
            self.disc(x, y + 1., r + i as f32, 0x0d000000);
        }
        self.disc(x, y, r + 0.7, 0x30000000);
        self.disc(x, y, r, 0xffffffff);
        self.disc(x, y, r - STROKE, self.palette.accent);
    }

    unsafe fn switch(&self, x: f32, y: f32, motion: &Motion) {
        let t = motion.value().clamp(0., 1.);
        let track = mix_color(self.palette.switch_off, self.palette.accent, t);
        self.block(x, y - 9., 34., 18., 9., track);
        // Stretch at mid-travel and settle back to a circle at both ends.
        let stretch = 4. * t * (1. - t);
        let width = 12. + 4. * stretch;
        let radius = 6. - 0.4 * stretch;
        self.block(
            x + 9. + 16. * t - width / 2.,
            y - radius,
            width,
            2. * radius,
            radius,
            0xffffffff,
        );
    }

    unsafe fn row_highlight(&self, p: &Panel, i: usize, hit: Hit, y: f32, height: f32) {
        let t = p.row_fades.get(i).map_or(0., Motion::value);
        if t > 0. {
            let w = 188. * (0.94 + 0.06 * t);
            let h = height * (0.91 + 0.09 * t);
            let a = if p.pressed == hit { 34. } else { 21. };
            self.block(
                114. - w / 2.,
                y - h / 2.,
                w,
                h,
                10.,
                self.palette.wash((t * a).round() as u32),
            );
        }
    }

    unsafe fn menu(&self, p: &Panel) {
        for (i, y, text) in [
            (0, 41., "调节亮度"),
            (1, 81., "开机启动"),
            (MENU_UPDATE, 229., p.updater.label()),
            (MENU_EXIT, 269., "退出 Apollo"),
        ] {
            let hit = Hit::MenuItem(i);
            self.row_highlight(p, i, hit, y, 36.);
            self.button(hit, 40., y, 22., 0.);
            let error = i == 1 && !p.notice.is_empty();
            self.text(
                if error { p.notice } else { text },
                57.,
                y,
                if error || i == MENU_UPDATE {
                    146.
                } else {
                    103.
                },
                if error { 12. } else { 14. },
                false,
                if error {
                    self.palette.warning
                } else {
                    self.palette.menu_ink(i)
                },
                gd::StringAlignmentNear,
            );
            if i == 1 && !error {
                self.switch(160., y, &p.startup_switch);
            }
        }
        self.menu_group(p, &THEMES, &p.theme_selection);
        icon::draw_tray(self.g, 40., 156., self.tint(self.palette.text));
        self.text(
            "托盘图标",
            57.,
            156.,
            146.,
            14.,
            false,
            self.palette.text,
            gd::StringAlignmentNear,
        );
        self.menu_group(p, &TRAY_MODES, &p.tray_selection);
    }

    unsafe fn menu_group(&self, p: &Panel, group: &MenuGroup, selection: &MenuSelection) {
        let y = group.y as f32;
        const HEIGHT: f32 = 32.;
        let inner = HEIGHT - 2. * SEGMENT_INSET as f32;
        let pill = |x: f32, width: f32, h: f32, color: u32| {
            self.block(x, y - h / 2., width, h, h / 2., color);
        };
        pill(
            group.edges[0] as f32,
            (group.edges[group.titles.len()] - group.edges[0]) as f32,
            HEIGHT,
            self.palette.wash(13),
        );
        let (left, width) = selection.bounds();
        pill(left, width, inner, self.palette.selection);
        for (i, title) in group.titles.iter().enumerate() {
            let (left, width) = group.segment(i);
            let t = p.row_fades.get(i + group.first).map_or(0., Motion::value);
            pill(left, width, inner, self.palette.wash((t * 14.) as u32));
            let selected = selection.labels[i].value();
            let color = mix_color(self.palette.secondary, self.palette.text, selected);
            let center = left + width / 2.;
            if let Some(mode) = group.icons.get(i) {
                // Center a 14 px symbol, 5 px gap and two 12 px characters together.
                let x = center - 14.5;
                match mode {
                    TrayDisplay::Icon => {
                        icon::draw_sun(self.g, x, y, 0.78, 1.45, self.tint(color));
                    }
                    TrayDisplay::Number => icon::draw_hash(self.g, x, y, self.tint(color)),
                }
                self.label(title, center + 9.5, y, width - 19., 12., false, color);
            } else {
                self.label(title, center, y, width, 12., false, color);
            }
        }
    }

    // The trigger and every option use identical capsule geometry, even on hover.
    unsafe fn rate_pill(&self, y: f32, emphasis: f32) {
        let h = RATE_HEIGHT as f32;
        let alpha = (12. + 16. * emphasis).round() as u32;
        self.block(
            CONTENT_LEFT as f32,
            y - h / 2.,
            CONTENT_WIDTH as f32,
            h,
            h / 2.,
            self.palette.wash(alpha),
        );
    }

    unsafe fn rate_row(&self, p: &Panel, screen: &Screen) {
        let y = RATE_Y as f32;
        if let Some(t) = &p.trial {
            let w = (CONTENT_WIDTH - RATE_GAP) as f32 / 2.;
            let h = RATE_HEIGHT as f32;
            for (hit, x, title) in [
                (
                    Hit::Revert,
                    CONTENT_LEFT as f32 + w / 2.,
                    String::from("还原"),
                ),
                (
                    Hit::Keep,
                    CONTENT_RIGHT as f32 - w / 2.,
                    format!("保留 {}s", t.remaining()),
                ),
            ] {
                self.block(
                    x - w / 2.,
                    y - h / 2.,
                    w,
                    h,
                    h / 2.,
                    if hit == Hit::Keep {
                        self.palette.accent
                    } else {
                        self.palette.wash(0x19)
                    },
                );
                if p.hover == hit {
                    self.block(
                        x - w / 2.,
                        y - h / 2.,
                        w,
                        h,
                        h / 2.,
                        self.palette.wash(0x19),
                    );
                }
                self.label(
                    &title,
                    x,
                    y,
                    w,
                    12.,
                    true,
                    if hit == Hit::Keep {
                        0xffffffff
                    } else {
                        self.palette.text
                    },
                );
            }
            return;
        }
        let rates = &screen.rates;
        if rates.current == 0 {
            return;
        }
        let multiple = rates.choices.len() > 1;
        let open = p.dropdown.value();
        let hover = p.rate_hover.value();
        self.rate_pill(y, hover.max(open * 0.75));
        if multiple {
            self.layer(1., 1., y, || {
                gd::GdipTranslateWorldTransform(
                    self.g,
                    (CONTENT_RIGHT - 17) as f32,
                    y,
                    gd::MatrixOrderPrepend,
                );
                gd::GdipRotateWorldTransform(self.g, 180. * open, gd::MatrixOrderPrepend);
                self.button(Hit::Rate, 0., 0., 20., 0.);
            });
        }
        self.label(
            "刷新率",
            (CONTENT_LEFT + 31) as f32,
            y,
            60.,
            14.,
            false,
            self.palette.caption,
        );
        self.label(
            &format!("{} Hz", rates.current),
            (CONTENT_RIGHT - if multiple { 63 } else { 42 }) as f32,
            y,
            78.,
            14.,
            true,
            self.palette.text,
        );
    }

    unsafe fn choices(&self, p: &Panel, screen: &Screen) {
        let rates = &screen.rates;
        let offset = p.list_offset.value();
        let count = rates.choices.len();
        let pitch = RATE_PITCH as f32;
        let top = LIST_TOP as f32;
        let height = LIST_HEIGHT as f32;
        let center = WIDTH as f32 / 2.;
        for (row, &hz) in rates.choices.iter().enumerate() {
            let slot = row as f32 - offset;
            let visibility = (slot + 1.).min(RATE_ROWS as f32 - slot).clamp(0., 1.);
            if visibility <= 0. {
                continue;
            }
            let y = top + RATE_HEIGHT as f32 / 2. + pitch * slot;
            let hover = p.row_fades.get(row).map_or(0., Motion::value);
            self.layer(visibility, 1., y, || {
                gd::GdipSetClipRect(
                    self.g,
                    CONTENT_LEFT as f32,
                    top,
                    CONTENT_WIDTH as f32,
                    height,
                    gd::CombineModeIntersect,
                );
                let selected = rates.current == hz;
                if selected {
                    self.rate_pill(y, 0.5);
                    self.disc((CONTENT_LEFT + 17) as f32, y, 4., self.palette.accent);
                }
                // Keep the glyphs on the same pixel grid throughout the hover fade.
                let tint = if p.pressed == Hit::RateItem(row) {
                    1.
                } else {
                    0.68 * hover
                };
                let color = mix_color(self.palette.text, self.palette.accent, tint);
                self.layer(1., 0.965 + 0.035 * visibility, y, || {
                    self.label(
                        &format!("{hz} Hz"),
                        center,
                        y,
                        (CONTENT_WIDTH - 42) as f32,
                        14.,
                        selected,
                        color,
                    );
                });
            });
        }
        if count > RATE_ROWS {
            let h = height * RATE_ROWS as f32 / count as f32;
            self.block(
                (CONTENT_RIGHT + 5) as f32,
                top + height * offset / count as f32,
                3.,
                h,
                1.5,
                self.palette.wash(0x70),
            );
            self.label(
                "滚轮查看更多",
                center,
                (CONTENT_BOTTOM - 7) as f32,
                CONTENT_WIDTH as f32,
                11.,
                false,
                self.palette.secondary,
            );
        }
    }

    unsafe fn presets(&self, p: &Panel) {
        let h = PRESET_HEIGHT as f32;
        let w = PRESET_WIDTH as f32;
        let left = CONTENT_LEFT as f32;
        for (i, level) in PRESETS.iter().enumerate() {
            let y = preset_y(i) as f32;
            let hover = p.preset_hover[i].value();
            let active = p.preset_selected[i].value();
            let fill = self.palette.wash((13. + hover * 13.) as u32);
            self.block(
                left,
                y - h / 2.,
                w,
                h,
                h / 2.,
                mix_color(fill, self.palette.accent, active),
            );
            self.label(
                &level.to_string(),
                left + w / 2.,
                y,
                w,
                13.,
                true,
                mix_color(self.palette.text, 0xffffffff, active),
            );
        }
    }

    unsafe fn brightness(&self, p: &Panel, screen: &Screen) {
        if screen.adjustable {
            let value = p.position.value();
            self.presets(p);
            self.slider(p, value);
            let left = CONTENT_LEFT as f32;
            let y = STEP_Y as f32;
            icon::draw_sun(self.g, left + 12., y, 1.2, 2., self.tint(self.palette.text));
            self.text(
                &(value.round() as i32).to_string(),
                left + 26.,
                y,
                60.,
                23.,
                true,
                self.palette.text,
                gd::StringAlignmentNear,
            );
            let cx = STEP_DIVIDER as f32;
            let h = STEP_HEIGHT as f32;
            self.block(
                cx - STEP_WIDTH as f32,
                y - h / 2.,
                2. * STEP_WIDTH as f32,
                h,
                h / 2.,
                self.palette.wash(0x16),
            );
            self.block(cx - 0.5, y - 7., 1., 14., 0.5, self.palette.wash(0x30));
        } else {
            self.label("亮度不可调", 114., 175., 176., 15., true, self.palette.text);
            self.label(
                "请检查显示器的 DDC/CI",
                114.,
                204.,
                180.,
                13.,
                false,
                self.palette.secondary,
            );
        }
        for (index, (hit, x, y, size)) in BUTTONS.iter().copied().enumerate() {
            if p.enabled(hit) && matches!(hit, Hit::Plus | Hit::Minus) {
                self.button(
                    hit,
                    x as f32,
                    y as f32,
                    size as f32,
                    p.hover_fade[index].value(),
                );
            }
        }
    }

    unsafe fn panel(&self, p: &Panel) {
        let screen = p.screens.get(p.index);
        let name = screen
            .map(|s| s.name.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or(if screen.is_none() && p.loading {
                "Apollo"
            } else {
                "显示器"
            });
        let multiple = p.screens.len() > 1;
        let title_y = if multiple { CONTENT_TOP + 12 } else { TITLE_Y };
        let title_width = CONTENT_WIDTH - if multiple { 48 } else { 0 };
        self.label(
            name,
            WIDTH as f32 / 2.,
            title_y as f32,
            title_width as f32,
            16.,
            true,
            self.palette.text,
        );
        if multiple && p.trial.is_none() {
            self.layer(1. - p.dropdown.value(), 1., title_y as f32, || {
                for (i, (hit, x, y, size)) in BUTTONS[..2].iter().copied().enumerate() {
                    self.button(
                        hit,
                        x as f32,
                        y as f32,
                        size as f32,
                        p.hover_fade[i].value(),
                    );
                }
            });
        }
        if let Some(screen) = screen {
            self.rate_row(p, screen);
            let open = p.dropdown.value();
            self.layer(1. - open * 1.6, 1. - open * 0.055, 190., || {
                self.brightness(p, screen)
            });
            self.layer(
                (open - 0.28) / 0.72,
                0.95 + 0.05 * open,
                LIST_TOP as f32,
                || self.choices(p, screen),
            );
        } else if p.loading {
            self.block(
                91.,
                (TOP - 23) as f32,
                46.,
                (BOTTOM - TOP + 46) as f32,
                23.,
                self.palette.wash(0x18),
            );
            self.label(
                "—",
                65.,
                STEP_Y as f32,
                82.,
                20.,
                false,
                self.palette.secondary,
            );
        } else {
            self.label(
                "未检测到显示器",
                114.,
                180.,
                182.,
                14.,
                false,
                self.palette.secondary,
            );
        }
        let status_y = (STEP_Y - STEP_HEIGHT / 2 - 10) as f32;
        self.layer(1. - p.dropdown.value() * 1.6, 1., status_y, || {
            let warning = if p.notice.is_empty() {
                screen.map_or("", |s| s.warning)
            } else {
                p.notice
            };
            let (text, color) = if !warning.is_empty() {
                (warning.to_owned(), self.palette.warning)
            } else if let Some(t) = &p.trial {
                (format!("正在试用 {} Hz", t.hz), self.palette.secondary)
            } else if multiple {
                (
                    format!("{} / {}", p.index + 1, p.screens.len()),
                    self.palette.secondary,
                )
            } else {
                return;
            };
            self.label(
                &text,
                WIDTH as f32 / 2.,
                status_y,
                CONTENT_WIDTH as f32,
                11.,
                false,
                color,
            );
        });
    }

    pub unsafe fn draw(&mut self, p: &Panel) {
        let light = p.theme_mix.value().clamp(0., 1.);
        self.palette = Palette::transition(light);
        gd::GdipGraphicsClear(self.g, 0);
        let edge = CARD_EDGE as f32;
        let width = WIDTH as f32 - 2. * edge;
        let h = if p.page == Page::Menu {
            (MENU_HEIGHT - 28) as f32
        } else {
            (CARD_BOTTOM - CARD_EDGE) as f32
        };
        // A low-opacity tail reaches zero before the edge of the layered window.
        for i in 1..=18 {
            let d = i as f32;
            let alpha = ((9. - 3. * light) * (1. - d / 19.).powf(1.5)).round() as u32;
            if alpha == 0 {
                continue;
            }
            self.block(
                edge - d,
                edge + 3. - d,
                width + 2. * d,
                h + 2. * d,
                18. + d,
                alpha << 24,
            );
        }
        self.block(edge, edge, width, h, 18., self.palette.border);
        self.block(
            edge + 1.,
            edge + 1.,
            width - 2.,
            h - 2.,
            17.,
            self.palette.panel,
        );
        if p.page == Page::Menu {
            self.menu(p);
        } else {
            self.panel(p);
        }
        gd::GdipFlush(self.g, gd::FlushIntentionSync);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_hover_retains_text_layout_and_only_selected_row_has_fill() {
        unsafe {
            let mut token = 0;
            let start = gd::GdiplusStartupInput {
                GdiplusVersion: 1,
                ..Default::default()
            };
            assert_eq!(gd::GdiplusStartup(&mut token, &start, null_mut()), gd::Ok);
            let mut p = Panel {
                page: Page::Rates,
                ..Default::default()
            };
            let mut display = Screen::default();
            display.rates.current = 100;
            display.rates.choices = vec![50, 100];
            p.screens.push(display);
            p.dropdown.snap(1.);
            p.row_fades.resize(2, Motion::default());
            for dpi in [96, 120, 144, 168, 192] {
                p.dpi = dpi;
                let h = HEIGHT + SHADOW_PAD * 2;
                let mut surface = Surface::new(p.px(WINDOW_WIDTH), p.px(h), h).unwrap();
                for theme in [0., 1.] {
                    p.theme_mix.snap(theme);
                    p.row_fades[0].snap(0.);
                    surface.draw(&p);
                    let layouts = surface.ink_centers.borrow().len();
                    for frame in 0..=10 {
                        p.row_fades[0].snap(frame as f32 / 10.);
                        surface.draw(&p);
                        assert_eq!(surface.ink_centers.borrow().len(), layouts);
                        let sample = |row| {
                            let mut color = 0;
                            let x = p.px(SHADOW_PAD + CONTENT_RIGHT - 24);
                            let y =
                                p.px(SHADOW_PAD + LIST_TOP + RATE_HEIGHT / 2 + row * RATE_PITCH);
                            assert_eq!(
                                gd::GdipBitmapGetPixel(surface.image, x, y, &mut color),
                                gd::Ok
                            );
                            color
                        };
                        assert_eq!(sample(0), surface.palette.panel);
                        assert_ne!(sample(1), surface.palette.panel);
                    }
                }
            }
            gd::GdiplusShutdown(token);
        }
    }

    #[test]
    fn theme_frames_preserve_endpoints_and_opacity() {
        assert_eq!(Palette::transition(0.), Palette::DARK);
        assert_eq!(Palette::transition(1.), Palette::LIGHT);
        let mut previous = Palette::DARK;
        for i in 1..=100 {
            let next = Palette::transition(i as f32 / 100.);
            assert!(next.panel >= previous.panel);
            assert!(next.text <= previous.text);
            assert_eq!(next.panel >> 24, 255);
            assert_eq!(next.wash(13) >> 24, 13);
            assert!((next.panel & 255).abs_diff(previous.panel & 255) <= 3);
            previous = next;
        }
    }
}
