//! Apollo 程序入口，处理面板交互、亮度调节和刷新率切换。
#![cfg_attr(not(test), windows_subsystem = "windows")]
#[cfg(test)]
mod app_icon;
mod device;
mod icon;
mod motion;
mod paint;
mod rates;
mod settings;
mod tray;
mod update;
use icon::TrayContent;
use motion::{smoothstep, Motion};
use settings::{Theme, TrayDisplay};
use tray::*;

use device::{Command, Reply, Worker};
use std::{
    cell::RefCell,
    mem::size_of,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::{
    core::{w, GUID},
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};

const TRAY: u32 = WM_APP + 1;
const RESULT: u32 = WM_APP + 2;
const UPDATE_RESULT: u32 = WM_APP + 3;
const AUTO_UPDATE: usize = 7;
const MOUSE_LEAVE: u32 = 0x02a3;
const WIDTH: i32 = 228;
const SHADOW_PAD: i32 = 8;
const WINDOW_WIDTH: i32 = WIDTH + 2 * SHADOW_PAD;
const HEIGHT: i32 = 368;
// Content bounds are measured from the visible card, excluding the shadow.
const CARD_EDGE: i32 = 12;
const CARD_BOTTOM: i32 = HEIGHT - 16;
const PANEL_PADDING: i32 = 16;
const CONTENT_LEFT: i32 = CARD_EDGE + PANEL_PADDING;
const CONTENT_TOP: i32 = CARD_EDGE + PANEL_PADDING;
const CONTENT_RIGHT: i32 = WIDTH - CONTENT_LEFT;
const CONTENT_BOTTOM: i32 = CARD_BOTTOM - PANEL_PADDING;
const CONTENT_WIDTH: i32 = CONTENT_RIGHT - CONTENT_LEFT;
const TITLE_Y: i32 = CONTENT_TOP + 7;
const RATE_TOP: i32 = CONTENT_TOP + 26;
const RATE_HEIGHT: i32 = 30;
const RATE_Y: i32 = RATE_TOP + RATE_HEIGHT / 2;
const RATE_GAP: i32 = 8;
const RATE_PITCH: i32 = RATE_HEIGHT + RATE_GAP;
const LIST_TOP: i32 = RATE_TOP + RATE_PITCH;
const LIST_HEIGHT: i32 = RATE_PITCH * RATE_ROWS as i32 - RATE_GAP;
const STEP_WIDTH: i32 = 40;
const STEP_HEIGHT: i32 = 36;
const STEP_Y: i32 = CONTENT_BOTTOM - STEP_HEIGHT / 2;
const STEP_DIVIDER: i32 = CONTENT_RIGHT - STEP_WIDTH;
const TOP: i32 = RATE_TOP + RATE_HEIGHT + 13 + 24;
const BOTTOM: i32 = CONTENT_BOTTOM - STEP_HEIGHT - 19 - 24;
const PRESETS: [i32; 4] = [100, 80, 60, 40];
const PRESET_WIDTH: i32 = 44;
const PRESET_HEIGHT: i32 = 30;

fn preset_y(i: usize) -> i32 {
    TOP + ((BOTTOM - TOP) * i as i32 + 1) / (PRESETS.len() as i32 - 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Hit {
    #[default]
    None,
    Track,
    Preset(usize),
    Minus,
    Plus,
    Previous,
    Next,
    MenuItem(usize),
    Rate,
    DismissRates,
    RateItem(usize),
    Keep,
    Revert,
}

const BUTTONS: [(Hit, i32, i32, i32); 4] = [
    (Hit::Previous, CONTENT_LEFT + 12, CONTENT_TOP + 12, 24),
    (Hit::Next, CONTENT_RIGHT - 12, CONTENT_TOP + 12, 24),
    (
        Hit::Minus,
        STEP_DIVIDER - STEP_WIDTH + STEP_HEIGHT / 2,
        STEP_Y,
        STEP_HEIGHT,
    ),
    (
        Hit::Plus,
        STEP_DIVIDER + STEP_WIDTH - STEP_HEIGHT / 2,
        STEP_Y,
        STEP_HEIGHT,
    ),
];
const FRAME: usize = 1;
const HOLD: usize = 2;
const BLUR: usize = 3;
const COUNTDOWN: usize = 4;
const RESCAN: usize = 5;
const AUTO_REFRESH: usize = 6;
const MENU_HEIGHT: i32 = 312;
const SEGMENT_INSET: i32 = 3;
const MENU_UPDATE: usize = 7;
const MENU_EXIT: usize = 8;

struct MenuGroup {
    first: usize,
    y: i32,
    edges: &'static [i32],
    titles: &'static [&'static str],
    icons: &'static [TrayDisplay],
}

const THEMES: MenuGroup = MenuGroup {
    first: 2,
    y: 121,
    edges: &[24, 100, 152, 204],
    titles: &["跟随系统", "浅色", "深色"],
    icons: &[],
};
const TRAY_MODES: MenuGroup = MenuGroup {
    first: 5,
    y: 189,
    edges: &[24, 114, 204],
    titles: &["图标", "数值"],
    icons: &TrayDisplay::OPTIONS,
};

impl MenuGroup {
    fn segment(&self, index: usize) -> (f32, f32) {
        let left = self.edges[index];
        let right = self.edges[index + 1];
        (
            (left + SEGMENT_INSET) as f32,
            (right - left - 2 * SEGMENT_INSET) as f32,
        )
    }

    fn hit(&self, x: i32) -> Hit {
        self.edges
            .windows(2)
            .position(|pair| (pair[0]..pair[1]).contains(&x))
            .map_or(Hit::None, |i| Hit::MenuItem(self.first + i))
    }
}

#[derive(Default)]
struct MenuSelection {
    from: (f32, f32),
    target: (f32, f32),
    started: Option<Instant>,
    labels: Vec<Motion>,
}

impl MenuSelection {
    const SLIDE_MS: f32 = 210.;
    const REBOUND_MS: f32 = 310.;
    const SETTLE_MS: f32 = 390.;

    fn position(&mut self, group: &MenuGroup, selected: usize, animate: bool) {
        let target = group.segment(selected);
        if animate && target == self.target {
            return;
        }
        // On reversal, start from the currently stretched outline.
        let animate = animate && !self.labels.is_empty();
        self.from = if animate { self.bounds() } else { target };
        self.target = target;
        self.started = animate.then(Instant::now);
        self.labels.resize(group.titles.len(), Motion::default());
        for (i, motion) in self.labels.iter_mut().enumerate() {
            let target = if selected == i { 1. } else { 0. };
            if animate {
                motion.smooth_to(target, Self::SLIDE_MS);
            } else {
                motion.snap(target);
            }
        }
    }

    fn elapsed_ms(&self) -> f32 {
        self.started.map_or(Self::SETTLE_MS, |start| {
            start.elapsed().as_secs_f32() * 1000.
        })
    }

    fn bounds(&self) -> (f32, f32) {
        self.sample(self.elapsed_ms())
    }

    fn sample(&self, ms: f32) -> (f32, f32) {
        if ms >= Self::SETTLE_MS {
            return self.target;
        }
        let (x, w) = self.from;
        let (end_x, end_w) = self.target;
        let t = (ms / Self::SLIDE_MS).min(1.);
        let slide = smoothstep(t);
        let distance = (end_x - x + (end_w - w) / 2.).abs();
        // Stretch in transit, then compress and rebound once around the
        // stationary target center. Leave room inside the track at both ends.
        const SQUASH: f32 = 0.34;
        const REBOUND: f32 = 0.12;
        let pulse = if t < 0.5 {
            smoothstep(t * 2.)
        } else if t < 1. {
            1. - (1. + SQUASH) * smoothstep(t * 2. - 1.)
        } else if ms < Self::REBOUND_MS {
            let recovery = (ms - Self::SLIDE_MS) / (Self::REBOUND_MS - Self::SLIDE_MS);
            -SQUASH + (SQUASH + REBOUND) * smoothstep(recovery)
        } else {
            let settle = (ms - Self::REBOUND_MS) / (Self::SETTLE_MS - Self::REBOUND_MS);
            REBOUND * (1. - smoothstep(settle))
        };
        let extra = (distance * 0.29).min(21.) * pulse;
        (
            x + (end_x - x) * slide - extra / 2.,
            w + (end_w - w) * slide + extra,
        )
    }

    fn moving(&self) -> bool {
        self.elapsed_ms() < Self::SETTLE_MS
    }
}

const RATE_ROWS: usize = 6;
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Page {
    #[default]
    Main,
    Menu,
    Rates,
}

fn guarded<T: Default>(f: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_default()
}

fn main() {
    unsafe {
        tray::run();
    }
}

fn percent_at(y: i32) -> i32 {
    ((BOTTOM - y.clamp(TOP, BOTTOM)) * 100 + (BOTTOM - TOP) / 2) / (BOTTOM - TOP)
}

fn thumb_at(percent: f32) -> f32 {
    BOTTOM as f32 - (BOTTOM - TOP) as f32 * percent / 100.
}

#[derive(Debug, Default)]
struct Screen {
    id: String,
    adjustable: bool,
    rates: rates::Rates,
    name: String,
    value: i32,
    confirmed: i32,
    revision: u64,
    warning: &'static str,
}

#[derive(Default)]
struct Panel {
    window: HWND,
    shown: bool,
    page: Page,
    anchor: POINT,
    updater: update::Updater,
    startup_switch: Motion,
    dropdown: Motion,
    rate_hover: Motion,
    preset_hover: [Motion; PRESETS.len()],
    preset_selected: [Motion; PRESETS.len()],
    row_fades: Vec<Motion>,
    list_offset: Motion,
    notice: &'static str,
    highlight: usize,
    keyboard_highlight: bool,
    scroll: usize,
    trial: Option<rates::Trial>,
    changing_mode: bool,
    origin: POINT,
    offset: i32,
    opacity: Motion,
    position: Motion,
    emphasis: Motion,
    hover_fade: [Motion; BUTTONS.len()],
    surface: Option<paint::Surface>,
    light_taskbar: bool,
    last_tray_content: TrayContent,
    tray_display: TrayDisplay,
    tray_selection: MenuSelection,
    tray_read_pending: bool,
    theme: Theme,
    theme_mix: Motion,
    theme_selection: MenuSelection,
    dirty: bool,
    taskbar: u32,
    version4: bool,
    dpi: i32,
    hover: Hit,
    pressed: Hit,
    grab_offset: i32,
    track_down_y: i32,
    dragging: bool,
    wheel: i32,
    worker: Option<Worker>,
    generation: u64,
    loading: bool,
    screens: Vec<Screen>,
    index: usize,
}

impl Panel {
    fn current_level(&self) -> Option<u8> {
        self.screens
            .get(self.index)
            .filter(|screen| screen.adjustable)
            .map(|screen| screen.value.clamp(0, 100) as u8)
    }

    fn px(&self, v: i32) -> i32 {
        (v * self.dpi + 48) / 96
    }

    fn sync_theme(&mut self) -> bool {
        let target = if self.theme.light() { 1. } else { 0. };
        if !self.shown && !self.opacity.moving() {
            self.theme_mix.snap(target);
            return false;
        }
        if self.theme_mix.target == target {
            return false;
        }
        self.theme_mix.smooth_to(target, 300.);
        true
    }

    fn tray_content(&self) -> TrayContent {
        match self.tray_display {
            TrayDisplay::Icon => TrayContent::Sun,
            TrayDisplay::Number => TrayContent::Number(self.current_level()),
        }
    }

    fn rows(&self) -> usize {
        match self.page {
            Page::Menu => MENU_EXIT + 1,
            Page::Rates => self
                .screens
                .get(self.index)
                .map_or(0, |s| s.rates.choices.len()),
            _ => 0,
        }
    }

    fn select_row(&mut self, delta: i32) {
        let n = self.rows();
        if n == 0 {
            return;
        }
        self.keyboard_highlight = true;
        self.highlight = (self.highlight as i32 + delta).rem_euclid(n as i32) as usize;
        self.scroll = self
            .scroll
            .min(self.highlight)
            .max((self.highlight + 1).saturating_sub(RATE_ROWS));
        self.hover = Hit::None;
    }

    fn scroll_rates(&mut self, delta: i32) {
        let limit = self.rows().saturating_sub(RATE_ROWS);
        if limit == 0 {
            self.select_row(delta);
            return;
        }
        let next = (self.scroll as i32 + delta).clamp(0, limit as i32) as usize;
        if next == self.scroll {
            return;
        }
        // Keep the hovered slot under the pointer as the list moves.
        self.highlight = next
            + self
                .highlight
                .saturating_sub(self.scroll)
                .min(RATE_ROWS - 1);
        self.scroll = next;
        self.hover = Hit::None;
        self.keyboard_highlight = true;
    }

    fn client_point(&self, x: i32, y: i32) -> (i32, i32) {
        (
            x * 96 / self.dpi - SHADOW_PAD,
            y * 96 / self.dpi - SHADOW_PAD,
        )
    }

    fn hit(&self, x: i32, y: i32) -> Hit {
        if self.page == Page::Menu {
            if !(20..208).contains(&x) {
                return Hit::None;
            }
            return match y {
                21..=60 => Hit::MenuItem(0),
                61..=100 => Hit::MenuItem(1),
                101..=140 => THEMES.hit(x),
                169..=208 => TRAY_MODES.hit(x),
                209..=248 => Hit::MenuItem(MENU_UPDATE),
                249..=288 => Hit::MenuItem(MENU_EXIT),
                _ => Hit::None,
            };
        }
        let in_rate = (CONTENT_LEFT..CONTENT_RIGHT).contains(&x)
            && (RATE_TOP..RATE_TOP + RATE_HEIGHT).contains(&y);
        if self.page == Page::Rates {
            let open = self.dropdown.value();
            let list_scale = 0.95 + 0.05 * open;
            let local_y = (y - LIST_TOP) as f32 / list_scale;
            let local_x = (x - WIDTH / 2) as f32 / list_scale + CONTENT_WIDTH as f32 / 2.;
            if (0.0..LIST_HEIGHT as f32).contains(&local_y)
                && (0.0..CONTENT_WIDTH as f32).contains(&local_x)
            {
                if open < 0.45 {
                    return Hit::None;
                }
                let row_y = self.list_offset.value() * RATE_PITCH as f32 + local_y;
                let row = (row_y / RATE_PITCH as f32).floor() as usize;
                if row < self.rows() && row_y % (RATE_PITCH as f32) < RATE_HEIGHT as f32 {
                    return Hit::RateItem(row);
                }
                return Hit::None;
            }
            return if in_rate {
                Hit::Rate
            } else {
                Hit::DismissRates
            };
        }
        if in_rate {
            if self.trial.is_some() {
                return if x < 114 { Hit::Revert } else { Hit::Keep };
            }
            if self
                .screens
                .get(self.index)
                .is_some_and(|s| s.rates.choices.len() > 1)
            {
                return Hit::Rate;
            }
        }
        if self.dropdown.value() > 0.45 {
            return Hit::None;
        }
        for (hit, cx, cy, size) in BUTTONS {
            let horizontal = match hit {
                Hit::Minus => (STEP_DIVIDER - STEP_WIDTH..STEP_DIVIDER).contains(&x),
                Hit::Plus => (STEP_DIVIDER..STEP_DIVIDER + STEP_WIDTH).contains(&x),
                _ => (cx - size / 2..cx + size / 2).contains(&x),
            };
            if self.enabled(hit) && horizontal && (cy - size / 2..cy + size / 2).contains(&y) {
                return hit;
            }
        }
        if self.enabled(Hit::Track) && (CONTENT_LEFT..CONTENT_LEFT + PRESET_WIDTH).contains(&x) {
            for i in 0..PRESETS.len() {
                let top = preset_y(i) - PRESET_HEIGHT / 2;
                if (top..top + PRESET_HEIGHT).contains(&y) {
                    return Hit::Preset(i);
                }
            }
        }
        if self.enabled(Hit::Track)
            && (x - WIDTH / 2).abs() <= 28
            && (TOP - 24..=BOTTOM + 24).contains(&y)
        {
            return Hit::Track;
        }
        Hit::None
    }

    fn enabled(&self, hit: Hit) -> bool {
        match hit {
            Hit::Previous | Hit::Next => self.screens.len() > 1 && self.trial.is_none(),
            Hit::Track | Hit::Preset(_) | Hit::Plus | Hit::Minus => {
                self.screens.get(self.index).is_some_and(|s| s.adjustable)
            }
            _ => true,
        }
    }

    fn reset(&mut self) {
        self.hover = Hit::None;
        self.pressed = Hit::None;
        self.keyboard_highlight = false;
        self.wheel = 0;
    }

    fn can_refresh(&self) -> bool {
        if self.loading
            || self.changing_mode
            || self.trial.is_some()
            || self.screens.iter().any(|s| s.revision != 0)
        {
            return false;
        }
        if !self.shown || self.page == Page::Menu {
            return self.tray_display == TrayDisplay::Number
                && !self.tray_read_pending
                && self.current_level().is_some();
        }
        self.page == Page::Main && self.pressed == Hit::None && !self.dropdown.moving()
    }

    fn refresh_brightness(&mut self) {
        if !self.can_refresh() {
            return;
        }
        if self.shown && self.page == Page::Main {
            self.scan();
        } else {
            // Only the selected monitor needs a read when the tray shows a number.
            let read = Command::ReadLevel(self.generation, self.screens[self.index].id.clone());
            self.tray_read_pending = self
                .worker
                .as_ref()
                .is_some_and(|w| w.tx.send(read).is_ok());
        }
    }

    fn scan(&mut self) {
        if self.loading || self.trial.is_some() || self.changing_mode {
            return;
        }
        self.generation += 1;
        for s in &mut self.screens {
            s.revision = 0;
        }
        if self.worker.is_none() {
            self.worker = Worker::start(self.window);
        }
        self.loading = self
            .worker
            .as_ref()
            .is_some_and(|w| w.tx.send(Command::Scan(self.generation)).is_ok());
        if !self.loading {
            self.notice = "检测显示器失败";
        }
    }

    fn receive(&mut self) {
        while let Some(reply) = self.worker.as_ref().and_then(|w| w.rx.try_recv().ok()) {
            match reply {
                Reply::Found(id, screens) if id == self.generation => {
                    self.loading = false;
                    // A result from before a display mode switch must not replace its target.
                    if self.trial.is_some() || self.changing_mode {
                        continue;
                    }
                    let selected = self.screens.get(self.index).map(|s| &s.id);
                    let next = selected
                        .and_then(|id| screens.iter().position(|s| s.id == *id))
                        .unwrap_or(0);
                    let same =
                        selected.is_some_and(|id| screens.get(next).is_some_and(|s| s.id == *id));
                    let mut screens = screens;
                    // A drag may have begun on the cached frame while discovery was running.
                    for current in &mut screens {
                        if let Some(old) = self
                            .screens
                            .iter()
                            .find(|s| s.id == current.id && s.revision != 0)
                        {
                            current.value = old.value;
                            current.revision = old.revision;
                        }
                    }
                    if self.page == Page::Rates
                        && (!same
                            || self.screens[self.index].rates.choices
                                != screens[next].rates.choices)
                    {
                        self.page = Page::Main;
                        self.reset();
                    }
                    self.screens = screens;
                    self.index = next;
                    if !same {
                        if self.page == Page::Main {
                            self.reset();
                        }
                        self.snap_position();
                    }
                }
                Reply::Level(generation, id, level) => {
                    self.tray_read_pending = false;
                    if generation != self.generation || (self.shown && self.page != Page::Menu) {
                        continue;
                    }
                    if let (Some(screen), Some(value)) = (self.screens.get_mut(self.index), level) {
                        if screen.id == id && screen.revision == 0 && screen.value != value {
                            screen.value = value;
                            screen.confirmed = value;
                            self.snap_position();
                        }
                    }
                }
                Reply::Written {
                    generation,
                    id,
                    revision,
                    ok,
                    actual,
                    saved,
                } if generation == self.generation => {
                    let Some(screen) = self.screens.iter_mut().find(|s| s.id == id) else {
                        continue;
                    };
                    if let Some(value) = actual {
                        screen.confirmed = value;
                    }
                    if revision == screen.revision {
                        screen.revision = 0;
                        screen.value = screen.confirmed;
                        screen.warning = if !ok {
                            "调节失败，请重试"
                        } else if actual.is_none() {
                            "暂时无法确认亮度"
                        } else if !saved {
                            "未保存开机亮度"
                        } else {
                            ""
                        };
                    }
                }
                _ => {}
            }
        }
    }

    fn track_input(&mut self, msg: u32, x: i32, y: i32) {
        if msg == WM_LBUTTONDOWN {
            self.track_down_y = y;
            self.dragging = false;
            let current = self.position.value();
            let offset = y - thumb_at(current).round() as i32;
            let on_thumb = (x - WIDTH / 2).pow(2) + offset.pow(2) <= 14 * 14;
            self.grab_offset = if on_thumb { offset } else { 0 };
            if !on_thumb {
                self.change(0, Some(percent_at(y)));
            } else if self.position.moving() {
                // Grabbing a moving thumb stops the old destination.
                self.set_brightness(current.round() as i32, true);
            }
        } else if self.dragging || (y - self.track_down_y).abs() >= 3 {
            self.dragging = true;
            self.set_brightness(percent_at(y - self.grab_offset), true);
        }
    }

    fn change(&mut self, delta: i32, absolute: Option<i32>) {
        if let Some(s) = self.screens.get(self.index) {
            self.set_brightness(absolute.unwrap_or(s.value + delta).clamp(0, 100), false);
        }
    }

    fn set_brightness(&mut self, value: i32, drag: bool) {
        let Some(screen) = self.screens.get_mut(self.index) else {
            return;
        };
        if !screen.adjustable {
            return;
        }
        if screen.value == value && screen.warning.is_empty() {
            if drag {
                self.position.snap(value as f32);
            }
            return;
        }
        let mut position = self.position;
        if drag {
            position.snap(value as f32);
        } else {
            position.brightness(value);
        }
        let command = Command::Write {
            generation: self.generation,
            id: screen.id.clone(),
            revision: screen.revision + 1,
            value,
            transition: position,
        };
        if self
            .worker
            .as_ref()
            .is_some_and(|w| w.tx.send(command).is_ok())
        {
            self.position = position;
            screen.revision += 1;
            screen.value = value;
            screen.warning = "";
        } else {
            screen.warning = "调节失败，请重试";
        }
    }

    fn snap_position(&mut self) {
        if let Some(screen) = self.screens.get(self.index) {
            self.position.snap(screen.value as f32);
            for (motion, preset) in self.preset_selected.iter_mut().zip(PRESETS) {
                motion.snap(if screen.value == preset { 1. } else { 0. });
            }
        }
    }

    fn animating_controls(&self) -> bool {
        self.position.moving()
            || self.emphasis.moving()
            || self.hover_fade.iter().any(Motion::moving)
            || self.startup_switch.moving()
            || self.theme_mix.moving()
            || self.theme_selection.moving()
            || self.tray_selection.moving()
            || self.dropdown.moving()
            || self.rate_hover.moving()
            || self.preset_hover.iter().any(Motion::moving)
            || self.preset_selected.iter().any(Motion::moving)
            || self.list_offset.moving()
            || self.row_fades.iter().any(Motion::moving)
    }

    fn update_motion(&mut self) {
        let expanded = self.page == Page::Rates;
        self.dropdown.smooth_to(
            if expanded { 1. } else { 0. },
            if expanded { 220. } else { 185. },
        );
        for (i, motion) in self.preset_hover.iter_mut().enumerate() {
            let hit = Hit::Preset(i);
            let active = self
                .screens
                .get(self.index)
                .is_some_and(|s| s.adjustable && s.value == PRESETS[i]);
            self.preset_selected[i].smooth_to(if active { 1. } else { 0. }, 180.);
            motion.to(
                if self.pressed == hit {
                    2.
                } else if self.hover == hit {
                    1.
                } else {
                    0.
                },
                140.,
            );
        }
        let over_rate = self.hover == Hit::Rate;
        self.rate_hover.to(if over_rate { 1. } else { 0. }, 165.);
        if expanded || self.page == Page::Menu {
            let rows = self.rows();
            self.row_fades.resize_with(rows, Motion::default);
            for (i, fade) in self.row_fades.iter_mut().enumerate() {
                let active = match self.hover {
                    Hit::MenuItem(row) | Hit::RateItem(row) => row == i,
                    Hit::None => self.keyboard_highlight && i == self.highlight,
                    _ => false,
                };
                fade.to(if active { 1. } else { 0. }, 155.);
            }
            if expanded {
                self.list_offset.to(self.scroll as f32, 185.);
            }
        }
        if let Some(screen) = self.screens.get(self.index) {
            // Local writes already set this target. Animate external changes and readback corrections.
            if self.position.target != screen.value as f32 {
                self.position.brightness(screen.value);
            }
        }
        self.emphasis.to(
            if self.pressed == Hit::Track {
                0.5
            } else if self.hover == Hit::Track {
                1.
            } else {
                0.
            },
            180.,
        );
        for (motion, (hit, _, _, _)) in self.hover_fade.iter_mut().zip(BUTTONS) {
            motion.to(
                if hit == self.pressed {
                    2.
                } else if hit == self.hover {
                    1.
                } else {
                    0.
                },
                if hit == self.pressed { 70. } else { 180. },
            );
        }
    }

    fn action(&mut self, hit: Hit) {
        if !self.enabled(hit) {
            return;
        }
        match hit {
            Hit::Preset(i) => self.change(0, Some(PRESETS[i])),
            Hit::Minus => self.change(-5, None),
            Hit::Plus => self.change(5, None),
            Hit::Previous => {
                self.index = (self.index + self.screens.len() - 1) % self.screens.len()
            }
            Hit::Next => self.index = (self.index + 1) % self.screens.len(),
            _ => {}
        }
        if matches!(hit, Hit::Next | Hit::Previous) {
            self.notice = "";
            self.snap_position();
            self.wheel = 0;
        }
    }
}

// Never retain a mutable borrow across calls that can re-enter the window procedure.
thread_local! {
    static PANEL: RefCell<Panel> = RefCell::new(Panel { dpi: 96, ..Default::default() });
}
fn state<R>(f: impl FnOnce(&mut Panel) -> R) -> R {
    PANEL.with_borrow_mut(f)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    guarded(|| dispatch(hwnd, msg, wp, lp))
}

unsafe fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            state(|s| s.window = null_mut());
            finish_trial(hwnd, false);
            unregister_icon(hwnd);
            if let Some(worker) = state(|s| s.worker.take()) {
                worker.finish();
            }
            state(|s| *s = Panel::default());
            PostQuitMessage(0);
        }
        WM_CLOSE => hide(hwnd),
        WM_ENDSESSION if wp != 0 => {
            DestroyWindow(hwnd);
        }
        WM_ACTIVATE
            if wp as u16 == WA_INACTIVE as u16 && state(|s| s.shown && !s.changing_mode) =>
        {
            deactivate(hwnd)
        }
        WM_DISPLAYCHANGE => {
            if state(|s| !s.changing_mode && s.trial.is_none()) {
                SetTimer(hwnd, RESCAN, 250, None);
            }
        }
        WM_TIMER if wp == AUTO_REFRESH => state(Panel::refresh_brightness),
        WM_TIMER if wp == AUTO_UPDATE => state(|s| s.updater.start(hwnd as usize, false)),
        UPDATE_RESULT => {
            if let Some(bytes) = state(|s| s.updater.finish(wp != 0)) {
                if update::install(&bytes).is_ok() {
                    DestroyWindow(hwnd);
                    return 0;
                }
                state(|s| s.updater.failed());
            }
            redraw(hwnd);
        }
        WM_TIMER if wp == RESCAN => {
            if !state(|s| s.loading) {
                KillTimer(hwnd, RESCAN);
                state(|s| s.scan());
            }
        }
        WM_TIMER if wp == COUNTDOWN => {
            if state(|s| s.trial.as_ref().is_some_and(|t| t.remaining() == 0)) {
                finish_trial(hwnd, false);
            }
            redraw(hwnd);
        }
        WM_THEMECHANGED | WM_SETTINGCHANGE | WM_SYSCOLORCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            update_theme(hwnd)
        }
        TRAY => tray_event(hwnd, wp, lp),
        WM_TIMER if wp == FRAME => frame(hwnd),
        WM_TIMER if wp == BLUR => check_blur(hwnd),
        WM_TIMER if wp == HOLD => {
            let hit = state(|s| s.pressed);
            if state(|s| s.shown && s.hover == hit) && matches!(hit, Hit::Minus | Hit::Plus) {
                state(|s| s.action(hit));
                SetTimer(hwnd, HOLD, 90, None);
                redraw(hwnd);
            } else {
                KillTimer(hwnd, HOLD);
            }
        }
        // Choose the cursor here so DefWindowProc never resets it to the class
        // arrow between consecutive mouse moves over the same control.
        WM_SETCURSOR if lp as u16 == HTCLIENT as u16 => {
            let mut point = POINT::default();
            if GetCursorPos(&mut point) == 0 || ScreenToClient(hwnd, &mut point) == 0 {
                return DefWindowProcW(hwnd, msg, wp, lp);
            }
            let cursor = state(|s| {
                if !s.shown || s.changing_mode {
                    return IDC_ARROW;
                }
                let (x, y) = s.client_point(point.x, point.y);
                match s.hit(x, y) {
                    Hit::None | Hit::DismissRates => IDC_ARROW,
                    _ => IDC_HAND,
                }
            });
            SetCursor(LoadCursorW(null_mut(), cursor));
            return 1;
        }
        WM_ERASEBKGND => return 1,
        RESULT => {
            state(Panel::receive);
            redraw(hwnd);
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL | WM_KEYDOWN
            if !state(|s| s.shown && !s.changing_mode) =>
        {
            return 0
        }
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
            let (hit, pressed, repaint) = state(|s| {
                let (x, y) = s.client_point(lp as i16 as i32, (lp >> 16) as i16 as i32);
                let hit = s.hit(x, y);
                let repaint = msg != WM_MOUSEMOVE
                    || hit != s.hover
                    || s.pressed == Hit::Track
                    || s.keyboard_highlight;
                s.hover = hit;
                s.keyboard_highlight = false;
                if msg == WM_LBUTTONDOWN {
                    s.pressed = hit;
                }
                if let Hit::MenuItem(i) | Hit::RateItem(i) = hit {
                    s.highlight = i;
                }
                if s.pressed == Hit::Track {
                    s.track_input(msg, x, y);
                }
                (hit, s.pressed, repaint)
            });
            if msg == WM_MOUSEMOVE {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
            } else if msg == WM_LBUTTONDOWN && hit != Hit::None {
                SetCapture(hwnd);
                if matches!(hit, Hit::Minus | Hit::Plus) {
                    state(|s| s.action(hit));
                    SetTimer(hwnd, HOLD, 350, None);
                }
            } else if msg == WM_LBUTTONUP {
                KillTimer(hwnd, HOLD);
                state(|s| s.pressed = Hit::None);
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
                if hit == pressed && !matches!(hit, Hit::Minus | Hit::Plus) {
                    activate(hwnd, hit);
                }
            }
            if repaint {
                redraw(hwnd);
            }
        }
        WM_CAPTURECHANGED | MOUSE_LEAVE => {
            KillTimer(hwnd, HOLD);
            state(|s| {
                if msg == MOUSE_LEAVE || s.pressed != Hit::None {
                    s.hover = Hit::None;
                    s.keyboard_highlight = false;
                }
                if msg == WM_CAPTURECHANGED {
                    s.pressed = Hit::None;
                }
            });
            redraw(hwnd);
        }
        WM_MOUSEWHEEL => {
            state(|s| {
                s.wheel += (wp >> 16) as i16 as i32;
                let steps = s.wheel / 120;
                s.wheel %= 120;
                if steps != 0 {
                    match s.page {
                        Page::Main if !s.dropdown.moving() => s.change(steps * 5, None),
                        Page::Rates => s.scroll_rates(-steps),
                        Page::Menu => s.select_row(-steps),
                        _ => {}
                    }
                }
            });
            redraw(hwnd);
        }
        WM_KEYDOWN => {
            if state(|s| s.page != Page::Main) {
                match wp as u16 {
                    VK_ESCAPE if state(|s| s.page == Page::Rates) => state(|s| s.page = Page::Main),
                    VK_ESCAPE => hide(hwnd),
                    VK_LEFT
                        if state(|s| s.page == Page::Menu && matches!(s.highlight, 3 | 4 | 6)) =>
                    {
                        state(|s| s.select_row(-1))
                    }
                    VK_RIGHT
                        if state(|s| s.page == Page::Menu && matches!(s.highlight, 2 | 3 | 5)) =>
                    {
                        state(|s| s.select_row(1))
                    }
                    VK_UP => state(|s| s.select_row(-1)),
                    VK_DOWN => state(|s| s.select_row(1)),
                    VK_RETURN | VK_SPACE => activate(
                        hwnd,
                        state(|s| {
                            if s.page == Page::Menu {
                                Hit::MenuItem(s.highlight)
                            } else {
                                Hit::RateItem(s.highlight)
                            }
                        }),
                    ),
                    _ => {}
                }
                redraw(hwnd);
                return 0;
            }
            if wp as u16 == VK_RETURN && lp & (1 << 30) == 0 && state(|s| s.trial.is_some()) {
                finish_trial(hwnd, true);
                redraw(hwnd);
                return 0;
            }
            if wp as u16 == VK_ESCAPE {
                hide(hwnd);
                return 0;
            }
            state(|s| match wp as u16 {
                VK_UP => s.change(1, None),
                VK_DOWN => s.change(-1, None),
                VK_ADD | VK_OEM_PLUS => s.action(Hit::Plus),
                VK_SUBTRACT | VK_OEM_MINUS => s.action(Hit::Minus),
                VK_LEFT => s.action(Hit::Previous),
                VK_RIGHT => s.action(Hit::Next),
                VK_HOME => s.change(0, Some(100)),
                VK_END => s.change(0, Some(0)),
                _ => {}
            });
            redraw(hwnd);
        }
        _ if msg >= 0xc000 && msg == state(|s| s.taskbar) => {
            register_icon(hwnd, false, settings::light_taskbar());
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(name: &str, value: i32) -> Screen {
        Screen {
            id: name.into(),
            name: name.into(),
            value,
            confirmed: value,
            adjustable: true,
            ..Default::default()
        }
    }
    #[test]
    fn slider_direction_bounds_and_inverse() {
        assert_eq!(percent_at(TOP - 60), 100);
        assert_eq!(percent_at(BOTTOM + 60), 0);
        for value in 0..=100 {
            assert_eq!(percent_at(thumb_at(value as f32).round() as i32), value);
        }
    }
    #[test]
    fn track_click_shares_the_transition_with_the_worker_and_drag_takes_over() {
        use std::sync::mpsc;
        let (tx, commands) = mpsc::channel();
        let (_results, rx) = mpsc::channel();
        let mut p = Panel {
            screens: vec![sample("A", 100)],
            worker: Some(Worker { tx, rx }),
            pressed: Hit::Track,
            ..Default::default()
        };
        p.snap_position();
        p.track_input(WM_LBUTTONDOWN, WIDTH / 2, BOTTOM);
        p.update_motion();
        let Command::Write {
            value, transition, ..
        } = commands.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(value, 0);
        assert!(transition.animated());
        assert!(p.position.animated());
        assert_eq!(transition.target, p.position.target);
        p.track_input(WM_MOUSEMOVE, WIDTH / 2, BOTTOM - 1);
        p.track_input(WM_LBUTTONUP, WIDTH / 2, BOTTOM);
        assert!(commands.try_recv().is_err());
        assert!(p.position.animated());
        p.position.snap(0.);
        p.track_input(WM_LBUTTONDOWN, WIDTH / 2, BOTTOM);
        p.track_input(WM_MOUSEMOVE, WIDTH / 2, (TOP + BOTTOM) / 2);
        assert_eq!(p.position.value(), 50.);
        assert!(!p.position.animated());
        let Command::Write {
            value, transition, ..
        } = commands.try_recv().unwrap()
        else {
            panic!()
        };
        assert_eq!(value, 50);
        assert!(!transition.animated());
    }

    #[test]
    fn unavailable_and_single_screen_controls() {
        let mut panel = Panel::default();
        assert_eq!(panel.hit(110, 180), Hit::None);
        panel.screens.push(Screen {
            adjustable: true,
            name: String::new(),
            value: 40,
            confirmed: 40,
            revision: 0,
            warning: "",
            ..Default::default()
        });
        assert_eq!(panel.hit(110, 180), Hit::Track);
        assert_eq!(panel.hit(174, 310), Hit::Plus);
        assert_eq!(panel.hit(STEP_DIVIDER - 1, STEP_Y), Hit::Minus);
        assert_eq!(panel.hit(STEP_DIVIDER, STEP_Y), Hit::Plus);
        assert_eq!(panel.hit(54, STEP_Y), Hit::None);
        assert_eq!(panel.hit(161, 39), Hit::None);
        assert_eq!(panel.hit(194, 39), Hit::None);
        assert_eq!(panel.hit(39, 70), Hit::None);
    }

    #[test]
    fn cached_screen_survives_hide_refresh_and_reordering() {
        use std::sync::mpsc;
        let (tx, _commands) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        let mut p = Panel {
            worker: Some(Worker { tx, rx }),
            screens: vec![sample("A", 80), sample("B", 40)],
            index: 1,
            ..Default::default()
        };
        p.snap_position();
        p.reset();
        p.scan();
        assert!(p.loading);
        assert_eq!(p.screens[p.index].name, "B");
        assert_eq!(p.position.value(), 40.);
        p.change(5, None);
        results
            .send(Reply::Found(1, vec![sample("B", 40), sample("A", 80)]))
            .unwrap();
        p.receive();
        assert_eq!(p.index, 0);
        assert_eq!(p.screens[0].value, 45);
        assert_eq!(p.screens[0].confirmed, 40);
        p.scan();
        p.pressed = Hit::Track;
        results
            .send(Reply::Found(2, vec![sample("A", 80)]))
            .unwrap();
        p.receive();
        assert_eq!(p.pressed, Hit::None);
        assert_eq!(p.position.value(), 80.);
    }

    #[test]
    fn menu_and_rate_rows_have_independent_hits() {
        let mut p = Panel {
            page: Page::Menu,
            ..Default::default()
        };
        for i in 0..3 {
            assert_eq!(p.hit(80, 41 + 40 * i), Hit::MenuItem(i as usize));
        }
        assert_eq!(p.hit(110, 121), Hit::MenuItem(3));
        assert_eq!(p.hit(165, 121), Hit::MenuItem(4));
        assert_eq!(p.hit(110, 161), Hit::None);
        assert_eq!(p.hit(110, 189), Hit::MenuItem(5));
        assert_eq!(p.hit(114, 189), Hit::MenuItem(6));
        assert_eq!(p.hit(110, 229), Hit::MenuItem(MENU_UPDATE));
        assert_eq!(p.hit(110, 269), Hit::MenuItem(MENU_EXIT));
        assert_eq!(p.hit(110, 289), Hit::None);
        p.page = Page::Main;
        let mut screen = sample("27B30H", 65);
        screen.adjustable = false;
        screen.rates.choices = vec![50, 60, 75, 90, 100, 120, 144, 165];
        p.screens.push(screen);
        assert_eq!(p.hit(114, 180), Hit::None);
        assert_eq!(p.hit(114, 69), Hit::Rate);
        p.page = Page::Rates;
        p.dropdown.snap(1.);
        p.select_row(-1);
        p.list_offset.snap(p.scroll as f32);
        assert_eq!(p.hit(114, 302), Hit::RateItem(7));
        assert_eq!(p.hit(194, 39), Hit::DismissRates);
        assert_eq!(p.hit(114, 69), Hit::Rate);
    }
    #[test]
    fn panel_insets_and_rate_rows_match() {
        assert_eq!(CONTENT_LEFT - CARD_EDGE, PANEL_PADDING);
        assert_eq!(WIDTH - CARD_EDGE - CONTENT_RIGHT, PANEL_PADDING);
        assert_eq!(CONTENT_TOP - CARD_EDGE, PANEL_PADDING);
        assert_eq!(CARD_BOTTOM - (STEP_Y + STEP_HEIGHT / 2), PANEL_PADDING);
        let mut screen = sample("A", 55);
        screen.rates.choices = vec![50, 59, 60, 75, 100, 120];
        let mut p = Panel {
            screens: vec![screen],
            ..Default::default()
        };
        for x in CONTENT_LEFT..CONTENT_RIGHT {
            assert_eq!(p.hit(x, RATE_Y), Hit::Rate);
        }
        p.page = Page::Rates;
        p.dropdown.snap(1.);
        for i in 0..RATE_ROWS {
            let y = LIST_TOP + i as i32 * RATE_PITCH;
            for x in CONTENT_LEFT..CONTENT_RIGHT {
                assert_eq!(p.hit(x, y), Hit::RateItem(i));
                assert_eq!(p.hit(x, y + RATE_HEIGHT - 1), Hit::RateItem(i));
            }
            assert_ne!(p.hit(CONTENT_RIGHT, y), Hit::RateItem(i));
            assert_ne!(p.hit(WIDTH / 2, y + RATE_HEIGHT), Hit::RateItem(i));
        }
    }

    #[test]
    fn presets_target_selected_monitor_and_leave_navigation_clear() {
        use std::sync::mpsc;
        let (tx, commands) = mpsc::channel();
        let (_results, rx) = mpsc::channel();
        let mut p = Panel {
            worker: Some(Worker { tx, rx }),
            screens: vec![sample("A", 50), sample("B", 55)],
            index: 1,
            ..Default::default()
        };
        p.snap_position();
        assert_eq!(p.hit(BUTTONS[0].1, BUTTONS[0].2), Hit::Previous);
        for (i, level) in PRESETS.into_iter().enumerate() {
            let hit = p.hit(CONTENT_LEFT + PRESET_WIDTH / 2, preset_y(i));
            assert_eq!(hit, Hit::Preset(i));
            p.action(hit);
            p.update_motion();
            assert_eq!(p.preset_selected[i].target, 1.);
            assert!(
                matches!(commands.try_recv(),Ok(Command::Write{id,value,transition,..}) if id=="B" && value==level && transition.animated())
            );
        }
        assert_eq!(p.screens[0].value, 50);
        p.screens[1].adjustable = false;
        assert_eq!(p.hit(CONTENT_LEFT + PRESET_WIDTH / 2, TOP), Hit::None);
    }

    #[test]
    fn theme_changes_animate_only_while_visible() {
        let mut p = Panel {
            theme: Theme::Light,
            ..Default::default()
        };
        assert!(!p.sync_theme());
        assert_eq!(p.theme_mix.value(), 1.);
        assert!(!p.theme_mix.moving());
        p.shown = true;
        p.theme = Theme::Dark;
        assert!(p.sync_theme());
        assert_eq!(p.theme_mix.target, 0.);
        assert!(p.animating_controls());
        assert!(!p.sync_theme());
        p.theme = Theme::Light;
        assert!(p.sync_theme());
        assert_eq!(p.theme_mix.target, 1.);
        p.shown = false;
        assert!(!p.sync_theme());
        assert_eq!(p.theme_mix.value(), 1.);
        assert!(!p.theme_mix.moving());
    }

    #[test]
    fn menu_pills_match_their_click_targets() {
        let p = Panel {
            page: Page::Menu,
            ..Default::default()
        };
        for group in [&THEMES, &TRAY_MODES] {
            let mut selection = MenuSelection::default();
            for i in 0..group.titles.len() {
                selection.position(group, i, false);
                assert!(!selection.moving());
                let (x, width) = selection.bounds();
                let left = x as i32;
                let right = (x + width) as i32;
                assert_eq!(left - group.edges[i], SEGMENT_INSET);
                assert_eq!(group.edges[i + 1] - right, SEGMENT_INSET);
                for x in group.edges[i]..group.edges[i + 1] {
                    assert_eq!(p.hit(x, group.y), Hit::MenuItem(group.first + i));
                }
            }
        }
        assert!(THEMES.segment(0).1 > THEMES.segment(1).1);
        assert_eq!(THEMES.segment(1).1, THEMES.segment(2).1);
        assert_eq!(TRAY_MODES.segment(0).1, TRAY_MODES.segment(1).1);
    }

    #[test]
    fn menu_selection_stretches_and_settles_inside_both_tracks() {
        for group in [&THEMES, &TRAY_MODES] {
            for from in 0..group.titles.len() {
                for to in 0..group.titles.len() {
                    let mut selection = MenuSelection::default();
                    selection.position(group, from, false);
                    selection.position(group, to, true);
                    if from == to {
                        assert!(!selection.moving());
                        continue;
                    }
                    let start = group.segment(from);
                    let end = group.segment(to);
                    let center = |(x, width): (f32, f32)| x + width / 2.;
                    assert_eq!(selection.sample(0.), start);
                    let middle = selection.sample(MenuSelection::SLIDE_MS / 2.);
                    let stretch = middle.1 - (start.1 + end.1) / 2.;
                    assert!((15.0..=21.0).contains(&stretch));
                    let arrival = selection.sample(MenuSelection::SLIDE_MS);
                    assert!((5.0..=7.2).contains(&(end.1 - arrival.1)));
                    assert!((center(arrival) - center(end)).abs() < 0.001);
                    let rebound = selection.sample(MenuSelection::REBOUND_MS);
                    assert!((1.8..=2.6).contains(&(rebound.1 - end.1)));
                    for ms in 0..=MenuSelection::SETTLE_MS as u32 {
                        let (x, width) = selection.sample(ms as f32);
                        let inset = if (ms as f32) < MenuSelection::SLIDE_MS {
                            SEGMENT_INSET as f32
                        } else {
                            assert!((center((x, width)) - center(end)).abs() < 0.001);
                            1.7
                        };
                        assert!(x >= group.edges[0] as f32 + inset - 0.001);
                        assert!(x + width <= *group.edges.last().unwrap() as f32 - inset + 0.001);
                    }
                    assert_eq!(selection.sample(MenuSelection::SETTLE_MS), end);
                    selection.position(group, to, false);
                    assert_eq!(selection.bounds(), end);
                    assert!(!selection.moving());
                }
            }
        }
    }

    #[test]
    fn step_centers_match_capsule_ends() {
        let left = STEP_DIVIDER - STEP_WIDTH;
        let right = STEP_DIVIDER + STEP_WIDTH;
        assert_eq!(BUTTONS[2].1 - left, STEP_HEIGHT / 2);
        assert_eq!(right - BUTTONS[3].1, STEP_HEIGHT / 2);
        assert_eq!(BUTTONS[2].2, BUTTONS[3].2);
    }
    #[test]
    fn tray_reads_only_the_selected_display_and_rejects_stale_results() {
        use std::sync::mpsc;
        let (tx, commands) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        let mut p = Panel {
            screens: vec![sample("A", 80), sample("B", 40)],
            worker: Some(Worker { tx, rx }),
            ..Default::default()
        };
        p.action(Hit::Next);
        assert_eq!(p.tray_content(), TrayContent::Sun);
        assert!(!p.can_refresh());
        p.shown = true;
        p.page = Page::Menu;
        p.tray_display = TrayDisplay::Number;
        assert_eq!(p.tray_content(), TrayContent::Number(Some(40)));
        p.refresh_brightness();
        assert!(matches!(commands.try_recv(), Ok(Command::ReadLevel(0, id)) if id == "B"));
        assert!(!p.can_refresh());
        results.send(Reply::Level(0, "B".into(), Some(0))).unwrap();
        p.receive();
        assert_eq!(p.current_level(), Some(0));
        assert_eq!(p.position.value(), 0.);
        p.shown = false;
        assert_eq!(p.tray_content(), TrayContent::Number(Some(0)));
        p.refresh_brightness();
        p.scan();
        results.send(Reply::Level(0, "B".into(), Some(99))).unwrap();
        p.receive();
        assert_eq!(p.current_level(), Some(0));
        p.screens[1].adjustable = false;
        assert_eq!(p.tray_content(), TrayContent::Number(None));
        p.tray_display = TrayDisplay::Icon;
        assert_eq!(p.tray_content(), TrayContent::Sun);
    }

    #[test]
    fn automatic_refresh_waits_for_idle_controls() {
        let mut p = Panel {
            tray_display: TrayDisplay::Number,
            screens: vec![sample("27B30H", 42)],
            ..Default::default()
        };
        assert!(p.can_refresh());
        p.shown = true;
        assert!(p.can_refresh());
        p.pressed = Hit::Track;
        assert!(!p.can_refresh());
        p.reset();
        p.screens[0].revision = 1;
        assert!(!p.can_refresh());
        p.screens[0].revision = 0;
        p.page = Page::Rates;
        assert!(!p.can_refresh());
        p.page = Page::Main;
        p.loading = true;
        assert!(!p.can_refresh());
    }

    #[test]
    fn dropdown_hover_and_scroll_preserve_the_selected_mode() {
        let mut screen = sample("27B30H", 75);
        screen.rates.current = 100;
        screen.rates.choices = vec![50, 59, 60, 75, 100, 120, 144, 165];
        let mut p = Panel {
            screens: vec![screen],
            ..Default::default()
        };
        p.hover = p.hit(120, 69);
        p.update_motion();
        assert_eq!(p.rate_hover.target, 1.);
        p.page = Page::Rates;
        p.dropdown.snap(1.);
        p.hover = p.hit(120, 150);
        p.update_motion();
        assert_eq!(p.row_fades[1].target, 1.);
        p.hover = p.hit(120, 188);
        p.update_motion();
        assert_eq!(p.row_fades[1].target, 0.);
        assert_eq!(p.row_fades[2].target, 1.);
        p.scroll_rates(1);
        p.update_motion();
        assert_eq!(p.list_offset.target, 1.);
        assert_eq!(p.screens[0].rates.current, 100);
    }

    #[test]
    fn pending_changes_are_isolated_by_screen_and_scan() {
        use std::sync::mpsc;
        let (tx, commands) = mpsc::channel();
        let (results, rx) = mpsc::channel();
        let mut panel = Panel {
            worker: Some(Worker { tx, rx }),
            ..Default::default()
        };
        panel.scan();
        assert!(matches!(commands.try_recv(), Ok(Command::Scan(1))));
        results
            .send(Reply::Found(1, vec![sample("A", 93), sample("B", 30)]))
            .unwrap();
        panel.receive();
        panel.action(Hit::Plus);
        panel.action(Hit::Plus);
        assert_eq!(panel.screens[0].value, 100);
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::Write {
                id,value: 98,..}) if id=="A"
        ));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::Write {
                id,value: 100,..}) if id=="A"
        ));
        panel.action(Hit::Next);
        panel.action(Hit::Minus);
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::Write {
                id,value: 25,..}) if id=="B"
        ));
        let sent = |revision, ok, actual| Reply::Written {
            generation: 1,
            id: "A".into(),
            saved: true,
            revision,
            ok,
            actual,
        };
        results.send(sent(1, true, Some(98))).unwrap();
        panel.receive();
        assert_eq!(panel.screens[0].value, 100);
        results.send(sent(2, false, None)).unwrap();
        panel.receive();
        assert_eq!(panel.screens[0].value, 98);
        assert!(!panel.screens[0].warning.is_empty());
        assert_eq!(panel.screens[panel.index].value, 25);
        panel.scan();
        results
            .send(Reply::Found(2, vec![sample("C", 45)]))
            .unwrap();
        results.send(sent(1, true, Some(99))).unwrap();
        panel.receive();
        assert_eq!(panel.screens[panel.index].value, 45);
    }
}
