//! 管理系统托盘图标、弹窗定位和窗口消息循环。
use super::*;
use windows_sys::Win32::{Graphics::GdiPlus as gd, System::Threading::CreateMutexW};

pub(super) unsafe fn run() {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let preview = cfg!(debug_assertions)
        && std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--preview"));
    update::cleanup();
    let lock = if preview {
        // The launcher holds a workspace-specific event for the entire F5 session.
        use windows_sys::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
        let Some(name) = std::env::args_os()
            .nth(2)
            .and_then(|s| s.into_string().ok())
        else {
            return;
        };
        if !name.starts_with("Local\\Apollo.Preview.") {
            return;
        }
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr())
    } else {
        CreateMutexW(
            null(),
            0,
            w!("Local\\Apollo.6bb19325-a183-46a0-897f-991aa1bb7a84"),
        )
    };
    if lock.is_null() {
        return;
    }
    if !preview && GetLastError() == ERROR_ALREADY_EXISTS {
        CloseHandle(lock);
        return;
    }
    let mut token = 0;
    let startup = gd::GdiplusStartupInput {
        GdiplusVersion: 1,
        ..Default::default()
    };
    let started = gd::GdiplusStartup(&mut token, &startup, null_mut()) == gd::Ok;
    if !started || !message_loop(preview.then_some(lock)) {
        MessageBoxW(
            null_mut(),
            w!("无法初始化亮度托盘，请检查 Windows 任务栏是否可用"),
            w!("Apollo"),
            MB_ICONERROR,
        );
    }
    if started {
        gd::GdiplusShutdown(token);
    }
    CloseHandle(lock);
}

unsafe fn message_loop(stop_event: Option<HANDLE>) -> bool {
    let instance = GetModuleHandleW(null());
    let class = w!("Apollo.BrightnessPanel");
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: instance,
        // RT_GROUP_ICON 1 is embedded from assets/Apollo.ico by build.rs.
        hIcon: LoadIconW(instance, 1usize as *const u16),
        lpszClassName: class,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return false;
    }
    let hwnd = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
        class,
        w!("Apollo"),
        WS_POPUP,
        0,
        0,
        WIDTH,
        HEIGHT,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    if hwnd.is_null() {
        return false;
    }
    let taskbar = RegisterWindowMessageW(w!("TaskbarCreated"));
    state(|s| {
        s.window = hwnd;
        s.taskbar = taskbar;
        s.updater.preview = cfg!(debug_assertions) || stop_event.is_some();
        s.theme = Theme::load();
        s.tray_display = TrayDisplay::load();
        s.sync_theme();
    });
    if !register_icon(hwnd, false, settings::light_taskbar()) {
        DestroyWindow(hwnd);
        return false;
    }
    // F5 uses the same tray-only startup as normal and login launches.
    state(Panel::scan);
    SetTimer(hwnd, AUTO_REFRESH, 5000, None);
    if !cfg!(debug_assertions) && stop_event.is_none() {
        settings::migrate_startup();
        state(|s| s.updater.start(hwnd as usize, false));
        SetTimer(hwnd, AUTO_UPDATE, 6 * 60 * 60 * 1000, None);
    }
    let mut msg = MSG::default();
    loop {
        if let Some(stop) = stop_event {
            // Wait on the stop signal and the UI queue together, without polling.
            let result =
                MsgWaitForMultipleObjectsEx(1, &stop, u32::MAX, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            if result == WAIT_OBJECT_0 || result == WAIT_FAILED {
                DestroyWindow(hwnd);
                return result == WAIT_OBJECT_0;
            }
            if PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) == 0 {
                continue;
            }
            if msg.message == WM_QUIT {
                return true;
            }
        } else {
            match GetMessageW(&mut msg, null_mut(), 0, 0) {
                -1 => {
                    DestroyWindow(hwnd);
                    return false;
                }
                0 => return true,
                _ => {}
            }
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

fn identity(hwnd: HWND) -> NOTIFYICONDATAW {
    let hash = std::env::current_exe()
        .unwrap_or_default()
        .to_string_lossy()
        .to_uppercase()
        .bytes()
        .fold(0xcbf29ce484222325u64, |n, b| {
            (n ^ b as u64).wrapping_mul(0x100000001b3)
        });
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_GUID,
        guidItem: GUID::from_u128(
            0x6bb19325_a183_46a0_8000_000000000000 | (hash as u128 & 0x0fff_ffff_ffff_ffff),
        ),
        ..Default::default()
    }
}

unsafe fn brightness_icon(light: bool, content: TrayContent) -> HICON {
    const SIDE: i32 = 32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: SIDE,
            biHeight: -SIDE,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = null_mut();
    let color = CreateDIBSection(null_mut(), &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if color.is_null() {
        return null_mut();
    }
    if !icon::paint_tray(bits.cast(), SIDE, light, content) {
        DeleteObject(color);
        return null_mut();
    }
    let mask = CreateBitmap(SIDE, SIDE, 1, 1, [0u8; 128].as_ptr().cast());
    let icon = if mask.is_null() {
        null_mut()
    } else {
        let result = CreateIconIndirect(&ICONINFO {
            fIcon: 1,
            hbmColor: color,
            hbmMask: mask,
            ..Default::default()
        });
        DeleteObject(mask);
        result
    };
    DeleteObject(color);
    icon
}

pub(super) unsafe fn unregister_icon(hwnd: HWND) {
    Shell_NotifyIconW(NIM_DELETE, &identity(hwnd));
}

pub(super) unsafe fn register_icon(hwnd: HWND, modify: bool, light: bool) -> bool {
    let mut data = identity(hwnd);
    let content = state(|s| s.tray_content());
    data.hIcon = brightness_icon(light, content);
    if data.hIcon.is_null() {
        return false;
    }
    data.uFlags |= NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    data.uCallbackMessage = TRAY;
    let tip = match content {
        TrayContent::Number(Some(value)) => format!("Apollo · 显示器亮度 {value}"),
        _ => "Apollo · 显示器亮度".to_owned(),
    };
    for (slot, c) in data.szTip.iter_mut().zip(tip.encode_utf16()) {
        *slot = c;
    }
    let mut ok = modify && Shell_NotifyIconW(NIM_MODIFY, &data) != 0;
    if !ok {
        unregister_icon(hwnd);
        ok = Shell_NotifyIconW(NIM_ADD, &data) != 0;
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let v4 = ok && Shell_NotifyIconW(NIM_SETVERSION, &data) != 0;
        state(|s| s.version4 = v4);
    }
    if ok {
        state(|s| {
            s.light_taskbar = light;
            s.last_tray_content = content;
        });
    }
    DestroyIcon(data.hIcon);
    ok
}

pub(super) unsafe fn update_theme(hwnd: HWND) {
    let light = settings::light_taskbar();
    if state(|s| s.window == hwnd && s.light_taskbar != light) {
        register_icon(hwnd, true, light);
    }
    if state(Panel::sync_theme) {
        redraw(hwnd);
    }
}

unsafe fn icon_bounds(hwnd: HWND) -> Option<RECT> {
    let data = identity(hwnd);
    let id = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: hwnd,
        uID: data.uID,
        guidItem: data.guidItem,
    };
    let mut rect = RECT::default();
    (Shell_NotifyIconGetRect(&id, &mut rect) == 0).then_some(rect)
}

// Explorer may take focus on button-down, before sending NIN_SELECT on release.
// Keep the open intent until that same click has been consumed.
pub(super) unsafe fn deactivate(hwnd: HWND) {
    let mut pos = POINT::default();
    GetCursorPos(&mut pos);
    if icon_bounds(hwnd).map_or_else(
        || GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0,
        |r| PtInRect(&r, pos) != 0,
    ) {
        SetTimer(hwnd, BLUR, 125, None);
    } else {
        hide(hwnd);
    }
}
pub(super) unsafe fn check_blur(hwnd: HWND) {
    if GetAsyncKeyState(VK_LBUTTON as i32) < 0 || GetAsyncKeyState(VK_RBUTTON as i32) < 0 {
        return;
    }
    KillTimer(hwnd, BLUR);
    if GetForegroundWindow() != hwnd {
        hide(hwnd);
    }
}

pub(super) unsafe fn tray_event(hwnd: HWND, wp: WPARAM, lp: LPARAM) {
    let event = lp as u16 as u32;
    let v4 = state(|s| s.version4);
    let menu = if v4 {
        event == WM_CONTEXTMENU
    } else {
        event == WM_RBUTTONUP
    };
    let select = if v4 {
        event == NIN_SELECT || event == NIN_SELECT + 1
    } else {
        event == WM_LBUTTONUP
    };
    if !menu && !select {
        return;
    }
    KillTimer(hwnd, BLUR);
    if state(|s| s.shown && (s.page == Page::Menu) == menu) {
        hide(hwnd);
        return;
    }
    let clicked = POINT {
        x: wp as i16 as i32,
        y: (wp >> 16) as i16 as i32,
    };
    let fallback = (v4 && wp != 0 && (clicked.x, clicked.y) != (-1, -1)).then_some(clicked);
    show(
        hwnd,
        tray_anchor(hwnd, fallback),
        if menu { Page::Menu } else { Page::Main },
    );
}

unsafe fn work_area(point: POINT) -> Option<(HMONITOR, RECT)> {
    let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    (GetMonitorInfoW(monitor, &mut info) != 0).then_some((monitor, info.rcWork))
}

fn corner(r: RECT) -> POINT {
    POINT {
        x: r.right - 1,
        // Keep the fallback inside this monitor, even with a display directly below.
        y: r.bottom - 1,
    }
}

fn at_taskbar_edge(center: POINT, work: RECT, icon: RECT) -> bool {
    // Explorer can return the last position in a closed overflow window.
    let margin = (icon.bottom - icon.top).max(icon.right - icon.left);
    center.x <= work.left + margin
        || center.x >= work.right - margin
        || center.y <= work.top + margin
        || center.y >= work.bottom - margin
}

unsafe fn tray_anchor(hwnd: HWND, click: Option<POINT>) -> POINT {
    if let Some(r) = icon_bounds(hwnd).filter(|r| r.right > r.left && r.bottom > r.top) {
        let center = POINT {
            x: (r.left + r.right) / 2,
            y: (r.top + r.bottom) / 2,
        };
        if !MonitorFromPoint(center, MONITOR_DEFAULTTONULL).is_null()
            && work_area(center).is_some_and(|(_, work)| at_taskbar_edge(center, work, r))
        {
            return center;
        }
    }
    click
        .or_else(|| work_area(POINT::default()).map(|(_, r)| corner(r)))
        .unwrap_or_default()
}

fn panel_origin(point: POINT, r: RECT, width: i32, height: i32) -> (POINT, bool) {
    let above = point.y - height >= r.top;
    let y = if above { point.y - height } else { point.y };
    (
        POINT {
            x: (point.x - width / 2).min(r.right - width).max(r.left),
            y: y.min(r.bottom - height).max(r.top),
        },
        above,
    )
}

unsafe fn show(hwnd: HWND, point: POINT, page: Page) {
    finish_trial(hwnd, false);
    KillTimer(hwnd, BLUR);
    update_theme(hwnd);
    let Some((monitor, r)) = work_area(point) else {
        return;
    };
    let logical_height = if page == Page::Menu {
        MENU_HEIGHT
    } else {
        HEIGHT
    };
    let logical_height = logical_height + 2 * SHADOW_PAD;
    let (mut dpi, mut dy) = (96, 96);
    GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dy);
    let dpi = (dpi as i32)
        .max(96)
        .min((r.bottom - r.top) * 96 / logical_height)
        .min((r.right - r.left) * 96 / WINDOW_WIDTH)
        .max(1);
    let width = (WINDOW_WIDTH * dpi + 48) / 96;
    let height = (logical_height * dpi + 48) / 96;
    let Some(surface) = paint::Surface::new(width, height, logical_height) else {
        return;
    };
    let (origin, above) = panel_origin(point, r, width, height);
    state(|s| {
        s.dpi = dpi;
        s.origin = origin;
        s.offset = if above { s.px(12) } else { -s.px(12) };
        s.anchor = point;
        s.surface = Some(surface);
        s.reset();
        s.notice = "";
        s.highlight = 0;
        s.scroll = 0;
        s.page = page;
        s.dropdown.snap(0.);
        s.rate_hover.snap(0.);
        s.row_fades.clear();
        s.list_offset.snap(0.);
        if page == Page::Menu {
            s.theme_selection.position(&THEMES, s.theme as usize, false);
            s.tray_selection
                .position(&TRAY_MODES, s.tray_display as usize, false);
            s.startup_switch
                .snap(if settings::startup_enabled() { 1. } else { 0. });
        } else {
            s.scan();
        }
        s.shown = true;
        s.opacity.to(1., 180.);
    });
    redraw(hwnd);
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    SetFocus(hwnd);
}

pub(super) unsafe fn finish_trial(hwnd: HWND, keep: bool) {
    let Some(trial) = state(|s| s.trial.take()) else {
        return;
    };
    KillTimer(hwnd, COUNTDOWN);
    state(|s| s.changing_mode = true);
    let hz = trial.hz;
    let keep = keep && trial.remaining() > 0;
    let result = trial.finish(keep);
    state(|s| {
        s.changing_mode = false;
        if keep && result.is_ok() {
            if let Some(screen) = s.screens.get_mut(s.index) {
                screen.rates.current = hz;
            }
        }
        s.notice = result.err().unwrap_or("");
        if !s.window.is_null() {
            if s.loading {
                SetTimer(hwnd, RESCAN, 250, None);
            } else {
                s.scan();
            }
        }
    });
}

unsafe fn choose_rate(hwnd: HWND, row: usize) {
    let selection = state(|s| {
        if s.page != Page::Rates {
            return None;
        }
        s.page = Page::Main;
        s.reset();
        let screen = s.screens.get(s.index)?;
        let hz = *screen.rates.choices.get(row)?;
        if hz == screen.rates.current {
            return None;
        }
        s.changing_mode = true;
        Some((screen.id.clone(), screen.rates.clone(), hz))
    });
    let Some((id, rates, hz)) = selection else {
        return;
    };
    KillTimer(hwnd, RESCAN);
    let result = rates.try_rate(&id, hz);
    state(|s| {
        s.changing_mode = false;
        match result {
            Ok(trial) => s.trial = Some(trial),
            Err(msg) => {
                s.notice = msg;
                s.scan();
            }
        }
    });
    if state(|s| s.trial.is_some()) && SetTimer(hwnd, COUNTDOWN, 250, None) == 0 {
        finish_trial(hwnd, false);
    }
}

pub(super) unsafe fn activate(hwnd: HWND, hit: Hit) {
    match hit {
        Hit::MenuItem(0) => show(hwnd, state(|s| s.anchor), Page::Main),
        Hit::MenuItem(1) => state(|s| match settings::toggle_startup() {
            Ok(enabled) => {
                s.startup_switch
                    .smooth_to(if enabled { 1. } else { 0. }, 240.);
                s.notice = "";
            }
            Err(msg) => s.notice = msg,
        }),
        Hit::MenuItem(i @ 2..=4) => state(|s| {
            let theme = Theme::OPTIONS[i - THEMES.first];
            s.theme = theme;
            s.sync_theme();
            s.theme_selection.position(&THEMES, theme as usize, true);
            s.notice = if theme.save() {
                ""
            } else {
                "主题仅本次生效"
            };
        }),
        Hit::MenuItem(i @ 5..=6) => state(|s| {
            s.tray_display = TrayDisplay::OPTIONS[i - TRAY_MODES.first];
            s.tray_selection
                .position(&TRAY_MODES, s.tray_display as usize, true);
            s.refresh_brightness();
            s.notice = if s.tray_display.save() {
                ""
            } else {
                "托盘设置仅本次生效"
            };
        }),
        Hit::MenuItem(MENU_UPDATE) => state(|s| s.updater.start(hwnd as usize, true)),
        Hit::MenuItem(MENU_EXIT) => {
            DestroyWindow(hwnd);
        }
        Hit::Rate | Hit::DismissRates => state(|s| {
            s.reset();
            if hit == Hit::Rate {
                s.hover = Hit::Rate;
            }
            if s.page == Page::Rates {
                s.page = Page::Main;
                return;
            }
            if let Some(screen) = s
                .screens
                .get(s.index)
                .filter(|screen| screen.rates.choices.len() > 1)
            {
                s.notice = "";
                s.page = Page::Rates;
                s.highlight = screen
                    .rates
                    .choices
                    .iter()
                    .position(|&v| v == screen.rates.current)
                    .unwrap_or(0);
                s.scroll = s
                    .highlight
                    .saturating_sub(RATE_ROWS / 2)
                    .min(s.rows().saturating_sub(RATE_ROWS));
                s.list_offset.snap(s.scroll as f32);
            }
        }),
        Hit::RateItem(row) => choose_rate(hwnd, row),
        Hit::Keep | Hit::Revert => finish_trial(hwnd, hit == Hit::Keep),
        _ => state(|s| s.action(hit)),
    }
}

pub(super) unsafe fn hide(hwnd: HWND) {
    if !state(|s| s.shown) {
        return;
    }
    finish_trial(hwnd, false);
    KillTimer(hwnd, BLUR);
    KillTimer(hwnd, HOLD);
    state(|s| {
        s.shown = false;
        s.hover = Hit::None;
        s.pressed = Hit::None;
        s.opacity.to(0., 145.);
    });
    if GetCapture() == hwnd {
        ReleaseCapture();
    }
    redraw(hwnd);
}

pub(super) unsafe fn redraw(hwnd: HWND) {
    // Discovery and write confirmation also arrive while the panel is hidden.
    if let Some(light) = state(|s| {
        (s.window == hwnd && s.tray_content() != s.last_tray_content).then_some(s.light_taskbar)
    }) {
        register_icon(hwnd, true, light);
    }
    if state(|s| {
        if s.surface.is_none() {
            return false;
        }
        s.dirty = true;
        s.update_motion();
        true
    }) {
        frame(hwnd);
    }
}

pub(super) unsafe fn frame(hwnd: HWND) {
    let output = state(|s| {
        if !s.shown && !s.opacity.moving() {
            s.surface = None;
            s.reset();
            return None;
        }
        let mut surface = s.surface.take()?;
        // Reuse the rendered pixels for opacity/translation-only frames.
        let moving = s.animating_controls();
        if s.dirty || moving {
            surface.draw(s);
        }
        s.dirty = moving;
        let alpha = s.opacity.value();
        let pos = POINT {
            x: s.origin.x,
            y: s.origin.y + ((1. - alpha) * s.offset as f32).round() as i32,
        };
        let output = (
            surface.dc,
            surface.size,
            pos,
            (alpha * 255.).round() as u8,
            !s.shown || moving || s.opacity.moving(),
        );
        s.surface = Some(surface);
        Some(output)
    });
    let Some((dc, size, pos, opacity, animate)) = output else {
        KillTimer(hwnd, FRAME);
        ShowWindow(hwnd, SW_HIDE);
        return;
    };
    if animate {
        SetTimer(hwnd, FRAME, 15, None);
    } else {
        KillTimer(hwnd, FRAME);
    }
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: opacity,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    UpdateLayeredWindow(
        hwnd,
        null_mut(),
        &pos,
        &size,
        dc,
        &POINT::default(),
        0,
        &blend,
        ULW_ALPHA,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_stays_in_work_area_without_a_cursor() {
        let primary = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        let height = HEIGHT + 2 * SHADOW_PAD;
        let (pos, above) = panel_origin(corner(primary), primary, WINDOW_WIDTH, height);
        assert!(above);
        assert_eq!((pos.x, pos.y), (1676, 655));
        let icon = RECT {
            left: 1580,
            top: 1044,
            right: 1612,
            bottom: 1076,
        };
        assert!(!at_taskbar_edge(POINT { x: 1171, y: 612 }, primary, icon));
        let tray = POINT { x: 1596, y: 1060 };
        assert!(at_taskbar_edge(tray, primary, icon));
        let (pos, above) = panel_origin(tray, primary, WINDOW_WIDTH, height);
        assert!(above);
        assert_eq!((pos.x, pos.y), (1474, 656));
        let left = RECT {
            left: -1920,
            top: 40,
            right: 0,
            bottom: 1080,
        };
        let (pos, above) = panel_origin(
            POINT { x: -1910, y: 10 },
            left,
            WINDOW_WIDTH,
            MENU_HEIGHT + 2 * SHADOW_PAD,
        );
        assert!(!above);
        assert_eq!((pos.x, pos.y), (-1920, 40));
    }
}
