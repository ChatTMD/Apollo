//! 后台线程管理显示器句柄，按设备标识读写亮度，避免多屏顺序改变时调错设备。
use crate::{motion::Motion, rates::Rates, settings, Screen};
use std::{
    collections::HashMap,
    mem::size_of,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Devices::Display::*, Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::PostMessageW,
};

const LUMINANCE: u8 = 0x10;

struct Physical(HANDLE);
impl Drop for Physical {
    fn drop(&mut self) {
        unsafe {
            DestroyPhysicalMonitor(self.0);
        }
    }
}

#[derive(Clone, Copy)]
struct Range {
    min: u32,
    max: u32,
}

impl Range {
    fn percent(self, raw: u32) -> Option<i32> {
        if self.max <= self.min || !(self.min..=self.max).contains(&raw) {
            return None;
        }
        let span = u64::from(self.max - self.min);
        Some(((u64::from(raw - self.min) * 100 + span / 2) / span) as i32)
    }

    fn raw(self, percent: i32) -> u32 {
        self.min
            + ((u64::from(self.max - self.min) * percent.clamp(0, 100) as u64 + 50) / 100) as u32
    }
}

struct Monitor {
    path: String,
    handle: Physical,
    limits: Range,
    level: i32,
    vcp: bool,
}

impl Monitor {
    fn read(handle: HANDLE, vcp: bool) -> Option<(Range, i32)> {
        let (mut min, mut current, mut max) = (0, 0, 0);
        let ok = unsafe {
            if vcp {
                GetVCPFeatureAndVCPFeatureReply(
                    handle,
                    LUMINANCE,
                    null_mut(),
                    &mut current,
                    &mut max,
                )
            } else {
                GetMonitorBrightness(handle, &mut min, &mut current, &mut max)
            }
        };
        if ok == 0 {
            return None;
        }
        let range = Range { min, max };
        Some((range, range.percent(current)?))
    }

    fn set(&mut self, value: i32) -> bool {
        let raw = self.limits.raw(value);
        let handle = self.handle.0;
        let ok = unsafe {
            if self.vcp {
                SetVCPFeature(handle, LUMINANCE, raw)
            } else {
                SetMonitorBrightness(handle, raw)
            }
        };
        if ok != 0 {
            self.level = value;
        }
        ok != 0
    }

    fn write(&mut self, value: i32) -> (bool, Option<i32>) {
        let ok = self.set(value);
        let actual = Self::read(self.handle.0, self.vcp).map(|(_, percent)| percent);
        if let Some(level) = actual {
            self.level = level;
        }
        (ok, actual)
    }
}

unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
    // EnumDisplayMonitors calls synchronously on this thread.
    super::guarded(|| {
        unsafe {
            (&mut *(data as *mut Vec<HMONITOR>)).push(monitor);
        }
        1
    })
}

fn display_text(raw: &[u16]) -> String {
    String::from_utf16_lossy(&raw[..raw.iter().position(|&c| c == 0).unwrap_or(raw.len())])
}

// PHYSICAL_MONITOR often reports just "Generic PnP Monitor". Prefer the EDID
// name when the Windows display source identifies exactly one output.
unsafe fn model_names() -> HashMap<String, (String, String)> {
    let mut names = HashMap::new();
    let (mut paths, mut modes) = (0, 0);
    if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) != ERROR_SUCCESS {
        return names;
    }
    let mut routes = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut timings = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    if QueryDisplayConfig(
        QDC_ONLY_ACTIVE_PATHS,
        &mut paths,
        routes.as_mut_ptr(),
        &mut modes,
        timings.as_mut_ptr(),
        null_mut(),
    ) != ERROR_SUCCESS
    {
        return names;
    }
    for route in routes.iter().take(paths as usize) {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
        source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: route.sourceInfo.adapterId,
            id: route.sourceInfo.id,
        };
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        target.header = DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: route.targetInfo.adapterId,
            id: route.targetInfo.id,
        };
        if DisplayConfigGetDeviceInfo(&raw mut source.header) == 0
            && DisplayConfigGetDeviceInfo(&raw mut target.header) == 0
        {
            names
                .entry(display_text(&source.viewGdiDeviceName))
                .and_modify(|pair| *pair = (String::new(), String::new()))
                .or_insert_with(|| {
                    (
                        display_text(&target.monitorFriendlyDeviceName),
                        display_text(&target.monitorDevicePath),
                    )
                });
        }
    }
    names
}

pub fn matches_target(source: &str, id: &str) -> bool {
    !id.is_empty()
        && unsafe { model_names() }
            .get(source)
            .is_some_and(|(_, path)| path == id)
}

fn scan() -> (HashMap<String, Monitor>, Vec<Screen>) {
    let mut logical = Vec::<HMONITOR>::new();
    let mut devices = HashMap::new();
    let mut labels = Vec::new();
    unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            &mut logical as *mut _ as isize,
        );
    }
    let names = unsafe { model_names() };
    for screen in logical {
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if unsafe { GetMonitorInfoW(screen, &raw mut info.monitorInfo) } == 0 {
            continue;
        }
        let source = display_text(&info.szDevice);
        let mut count = 0;
        unsafe {
            GetNumberOfPhysicalMonitorsFromHMONITOR(screen, &mut count);
        }
        let mut physical = vec![PHYSICAL_MONITOR::default(); count as usize];
        if count > 0
            && unsafe { GetPhysicalMonitorsFromHMONITOR(screen, count, physical.as_mut_ptr()) } == 0
        {
            physical.clear();
        }
        let (model, path) = names
            .get(&source)
            .filter(|_| count <= 1)
            .cloned()
            .unwrap_or_default();
        let rates = if path.is_empty() {
            Rates::default()
        } else {
            Rates::read(&source)
        };
        if physical.is_empty() {
            physical.push(PHYSICAL_MONITOR::default());
        }
        for (slot, item) in physical.into_iter().enumerate() {
            let label = item.szPhysicalMonitorDescription;
            let name = if model.trim().is_empty() {
                display_text(&label)
            } else {
                model.clone()
            };
            let id = if path.is_empty() {
                format!("{source}:{slot}:{name}")
            } else {
                path.clone()
            };
            let mut screen = Screen {
                name,
                id: id.clone(),
                rates: rates.clone(),
                ..Default::default()
            };
            if !item.hPhysicalMonitor.is_null() {
                let handle = Physical(item.hPhysicalMonitor);
                for vcp in [false, true] {
                    let Some((limits, value)) = Monitor::read(handle.0, vcp) else {
                        continue;
                    };
                    let monitor = Monitor {
                        path: path.clone(),
                        handle,
                        limits,
                        level: value,
                        vcp,
                    };
                    screen.value = value;
                    screen.confirmed = value;
                    screen.adjustable = true;
                    devices.insert(id, monitor);
                    break;
                }
            }
            labels.push(screen);
        }
    }
    (devices, labels)
}

#[derive(Debug)]
pub(super) enum Command {
    Scan(u64),
    ReadLevel(u64, String),
    Write {
        generation: u64,
        id: String,
        revision: u64,
        value: i32,
        transition: Motion,
    },
    Finish(Sender<()>),
}

impl Command {
    fn replaces_write(&self, generation: u64, id: &str) -> bool {
        matches!(self, Self::Write { generation:g, id:other, .. } if *g==generation && other==id)
    }
}

#[derive(Debug)]
pub(super) enum Reply {
    Found(u64, Vec<Screen>),
    Level(u64, String, Option<i32>),
    Written {
        generation: u64,
        id: String,
        revision: u64,
        ok: bool,
        actual: Option<i32>,
        saved: bool,
    },
}

pub(super) struct Worker {
    pub tx: Sender<Command>,
    pub rx: Receiver<Reply>,
}

impl Worker {
    pub fn finish(self) {
        let (send, recv) = mpsc::channel();
        if self.tx.send(Command::Finish(send)).is_ok() {
            let _ = recv.recv_timeout(std::time::Duration::from_secs(3));
        }
    }

    pub fn start(hwnd: HWND) -> Option<Self> {
        let (tx, inbox) = mpsc::channel();
        let (out, rx) = mpsc::channel();
        let window = hwnd as isize;
        thread::Builder::new()
            .name("monitor-brightness".into())
            .spawn(move || run(window, inbox, out))
            .ok()?;
        Some(Self { tx, rx })
    }
}

// Sample the same clock as the slider, skipping missed frames when DDC is slow.
// Only the final write performs readback and updates the saved startup level.
fn ramp(
    monitor: &mut Monitor,
    mut motion: Motion,
    generation: u64,
    id: &str,
    inbox: &Receiver<Command>,
    pending: &mut Option<Command>,
) -> bool {
    if !motion.animated() {
        return true;
    }
    let target = motion.target as i32;
    // A slow scan or a reversal may leave the hardware ahead of the current frame.
    let frame = motion.value();
    let from = monitor.level as f32;
    if (frame - from).abs() > 12.
        || (frame - from) * (motion.target - from) < 0.
        || target == monitor.level
    {
        motion.snap(monitor.level as f32);
        motion.brightness(target);
    }
    let mut next = Instant::now();
    let mut last = monitor.limits.raw(monitor.level);
    while motion.moving() && pending.is_none() {
        let wait = next.saturating_duration_since(Instant::now());
        match inbox.recv_timeout(wait) {
            Ok(cmd) => {
                let replaced = cmd.replaces_write(generation, id);
                *pending = Some(cmd);
                return !replaced;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        next = Instant::now() + Duration::from_millis(24);
        let level = motion.value().round() as i32;
        let raw = monitor.limits.raw(level);
        if raw == monitor.limits.raw(target) {
            break;
        }
        if raw != last {
            if !monitor.set(level) {
                break;
            }
            last = raw;
        }
    }
    true
}

fn run(window: isize, inbox: Receiver<Command>, out: Sender<Reply>) {
    let mut monitors = HashMap::new();
    let mut generation = 0;
    let mut restore = std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--startup")
        && settings::startup_enabled();
    let mut pending = None;
    while let Some(mut cmd) = pending.take().or_else(|| inbox.recv().ok()) {
        while let Command::Write {
            generation: g, id, ..
        } = &cmd
        {
            let Ok(next) = inbox.try_recv() else {
                break;
            };
            if next.replaces_write(*g, id) {
                cmd = next;
            } else {
                pending = Some(next);
                break;
            }
        }
        let reply = match cmd {
            Command::Finish(done) => {
                monitors.clear();
                let _ = done.send(());
                break;
            }
            Command::Scan(seq) => {
                let first = generation == 0;
                generation = seq;
                let (mut found, mut labels) = scan();
                // A cold display may expose its model and modes before DDC responds.
                // Publish just the final result, and restore saved levels only once.
                let delays: &[u64] = if first { &[250, 600] } else { &[180] };
                for &delay in delays {
                    if !labels.is_empty()
                        && !labels
                            .iter()
                            .any(|s| !s.adjustable && (first || monitors.contains_key(&s.id)))
                    {
                        break;
                    }
                    drop(found);
                    thread::sleep(std::time::Duration::from_millis(delay));
                    (found, labels) = scan();
                }
                if restore {
                    for screen in &mut labels {
                        let Some(monitor) = found.get_mut(&screen.id) else {
                            continue;
                        };
                        if let Some(saved) =
                            settings::level(&monitor.path).filter(|&v| v != screen.value)
                        {
                            let (ok, actual) = monitor.write(saved);
                            screen.value = actual.unwrap_or(screen.value);
                            screen.confirmed = screen.value;
                            if !ok || actual.is_none() {
                                screen.warning = "亮度恢复失败";
                            }
                        }
                    }
                }
                restore = false;
                monitors = found;
                Reply::Found(seq, labels)
            }
            Command::ReadLevel(seq, id) => {
                let level = monitors
                    .get_mut(&id)
                    .filter(|_| generation == seq)
                    .and_then(|monitor| {
                        let (_, value) = Monitor::read(monitor.handle.0, monitor.vcp)?;
                        monitor.level = value;
                        Some(value)
                    });
                Reply::Level(seq, id, level)
            }
            Command::Write {
                generation: seq,
                id,
                revision,
                value,
                transition,
            } => {
                if generation != seq {
                    continue;
                }
                let (ok, actual, saved) = if let Some(monitor) = monitors.get_mut(&id) {
                    if !ramp(monitor, transition, seq, &id, &inbox, &mut pending) {
                        continue;
                    }
                    let (ok, actual) = monitor.write(value);
                    let saved = !ok || actual.is_none_or(|v| settings::remember(&monitor.path, v));
                    (ok, actual, saved)
                } else {
                    (false, None, false)
                };
                Reply::Written {
                    generation,
                    id,
                    revision,
                    ok,
                    actual,
                    saved,
                }
            }
        };
        if out.send(reply).is_err() {
            break;
        }
        unsafe {
            PostMessageW(window as HWND, super::RESULT, 0, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn interrupted_writes_only_replace_the_same_monitor() {
        let cmd = Command::Write {
            generation: 3,
            id: "A".into(),
            revision: 2,
            value: 30,
            transition: Motion::default(),
        };
        assert!(cmd.replaces_write(3, "A"));
        assert!(!cmd.replaces_write(3, "B"));
        assert!(!cmd.replaces_write(4, "A"));
        assert!(!Command::Scan(4).replaces_write(3, "A"));
    }

    #[test]
    fn native_range_and_rounding() {
        let range = Range { min: 12, max: 252 };
        for i in 0..=100 {
            assert_eq!(range.percent(range.raw(i)), Some(i));
        }
        assert_eq!(range.raw(-5), 12);
        assert_eq!(range.raw(105), 252);
        assert_eq!(range.percent(11), None);
        assert_eq!(Range { min: 1, max: 1 }.percent(1), None);
        assert_eq!(
            Range {
                min: 0,
                max: u32::MAX
            }
            .percent(u32::MAX),
            Some(100)
        );
    }
}
