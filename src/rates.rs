//! 枚举兼容当前显示模式的刷新率，支持试用、确认和还原。
use crate::device;
use std::{
    mem::size_of,
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Debug, Default, Clone)]
pub struct Rates {
    pub current: u32,
    pub choices: Vec<u32>,
    source: String,
}

fn mode(source: &[u16], index: u32) -> Option<DEVMODEW> {
    let mut m = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    (unsafe { EnumDisplaySettingsW(source.as_ptr(), index, &mut m) } != 0).then_some(m)
}

fn compatible(a: &DEVMODEW, b: &DEVMODEW) -> bool {
    a.dmPelsWidth == b.dmPelsWidth
        && a.dmPelsHeight == b.dmPelsHeight
        && a.dmBitsPerPel == b.dmBitsPerPel
        && unsafe { a.Anonymous2.dmDisplayFlags == b.Anonymous2.dmDisplayFlags }
}

impl Rates {
    pub fn read(source: &str) -> Self {
        let key: Vec<_> = source.encode_utf16().chain([0]).collect();
        let Some(active) = mode(&key, ENUM_CURRENT_SETTINGS) else {
            return Self::default();
        };
        let mut choices = vec![active.dmDisplayFrequency];
        let mut index = 0;
        while let Some(m) = mode(&key, index) {
            if m.dmDisplayFrequency > 1 && compatible(&m, &active) {
                choices.push(m.dmDisplayFrequency);
            }
            index += 1;
        }
        choices.sort_unstable();
        choices.dedup();
        if active.dmDisplayFrequency <= 1 {
            return Self::default();
        }
        Self {
            current: active.dmDisplayFrequency,
            choices,
            source: source.to_owned(),
        }
    }

    pub fn try_rate(&self, id: &str, hz: u32) -> Result<Trial, &'static str> {
        if !self.choices.contains(&hz) || !device::matches_target(&self.source, id) {
            return Err("显示器已变化，请重试");
        }
        let source: Vec<_> = self.source.encode_utf16().chain([0]).collect();
        let old = mode(&source, ENUM_CURRENT_SETTINGS).ok_or("读取刷新率失败")?;
        let latest = Self::read(&self.source);
        if old.dmDisplayFrequency != self.current || !latest.choices.contains(&hz) {
            return Err("模式已变化，请重试");
        }
        let mut trial = Trial {
            source,
            id: id.into(),
            old,
            hz,
            started: Instant::now(),
        };
        if !trial.apply(hz, CDS_TEST) || !trial.apply(hz, 0) {
            return Err("无法应用此刷新率");
        }
        if !trial.active() {
            trial.apply(self.current, 0);
            return Err("刷新率未生效");
        }
        trial.started = Instant::now();
        Ok(trial)
    }
}

pub struct Trial {
    source: Vec<u16>,
    id: String,
    old: DEVMODEW,
    pub hz: u32,
    started: Instant,
}
impl Trial {
    fn apply(&self, hz: u32, flags: CDS_TYPE) -> bool {
        let mut m = self.old;
        m.dmDriverExtra = 0;
        m.dmFields =
            DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFLAGS | DM_DISPLAYFREQUENCY;
        m.dmDisplayFrequency = hz;
        unsafe {
            ChangeDisplaySettingsExW(self.source.as_ptr(), &m, null_mut(), flags, null())
                == DISP_CHANGE_SUCCESSFUL
        }
    }
    fn active(&self) -> bool {
        mode(&self.source, ENUM_CURRENT_SETTINGS)
            .is_some_and(|m| compatible(&m, &self.old) && m.dmDisplayFrequency == self.hz)
    }
    pub fn remaining(&self) -> u64 {
        15u64.saturating_sub(self.started.elapsed().as_secs())
    }
    pub fn finish(self, keep: bool) -> Result<(), &'static str> {
        let source = String::from_utf16_lossy(&self.source[..self.source.len() - 1]);
        if !self.active() || !device::matches_target(&source, &self.id) {
            return Err("显示模式已变化");
        }
        if keep && self.apply(self.hz, CDS_UPDATEREGISTRY | CDS_NORESET) {
            return Ok(());
        }
        if !self.apply(self.old.dmDisplayFrequency, 0) {
            return Err("还原失败，请检查系统设置");
        }
        if keep {
            return Err("保存失败，已还原");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_frequency_may_vary() {
        let a = DEVMODEW {
            dmPelsWidth: 1920,
            dmPelsHeight: 1080,
            dmBitsPerPel: 32,
            dmDisplayFrequency: 60,
            ..Default::default()
        };
        let mut b = a;
        b.dmDisplayFrequency = 144;
        assert!(compatible(&a, &b));
        b.dmPelsWidth = 1280;
        assert!(!compatible(&a, &b));
        b = a;
        b.dmBitsPerPel = 16;
        assert!(!compatible(&a, &b));
    }
}
