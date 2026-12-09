//! Cached Home capacity presentation. No filesystem queries or GPUI dependencies.
use fm_platform_windows::shell_commands::features::home::capacity::{Capacity, Failure};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    Pending,
    Ready(Capacity),
    Unavailable(Failure),
}
#[derive(Clone, Debug)]
pub struct Drive {
    pub path: PathBuf,
    pub reading: Reading,
    pub eject: Option<fm_platform_windows::shell_commands::features::home::eject::Target>,
    network_path: Option<String>,
}
impl Drive {
    pub fn label(&self, letter: Option<char>) -> String {
        let root = letter.map(|letter| format!("{letter}:"))
            .unwrap_or_else(|| self.path.display().to_string());
        self.network_path.as_deref().and_then(share_name)
            .map_or_else(|| root.clone(), |share| format!("{share} ({root})"))
    }
}

fn share_name(unc: &str) -> Option<&str> {
    let share = unc.strip_prefix(r"\\")?.split('\\').nth(1)?;
    (!share.is_empty()).then_some(share)
}
#[derive(Default)]
pub struct Snapshot {
    generation: u64,
    pub drives: Vec<Drive>,
}
impl Snapshot {
    pub fn begin(&mut self, generation: u64, paths: Vec<PathBuf>) {
        self.generation = generation;
        let previous = std::mem::take(&mut self.drives);
        self.drives = paths
            .into_iter()
            .map(|path| {
                previous.iter().find(|drive| drive.path == path && matches!(drive.reading, Reading::Ready(_))).cloned()
                    .unwrap_or(Drive { path, reading: Reading::Pending, eject: None, network_path: None })
            })
            .collect();
    }
    pub fn apply(&mut self, generation: u64, path: &Path, result: Result<Capacity, Failure>) {
        if self.generation != generation {
            return;
        }
        if let Some(drive) = self.drives.iter_mut().find(|drive| drive.path == path) {
            drive.reading = match result {
                Ok(value) => Reading::Ready(value),
                Err(error) => Reading::Unavailable(error),
            };
        }
    }
    pub fn apply_network_names(
        &mut self, generation: u64, mappings: Vec<fm_platform_windows::shell_commands::features::home::NetworkDrive>,
    ) {
        if self.generation != generation {
            return;
        }
        for drive in &mut self.drives {
            drive.network_path = mappings.iter().find(|mapping| mapping.root == drive.path)
                .and_then(|mapping| mapping.unc.clone());
        }
    }

    pub fn finish(&mut self, generation: u64) {
        if self.generation != generation {
            return;
        }
        for drive in &mut self.drives {
            if drive.reading == Reading::Pending {
                drive.reading = Reading::Unavailable(Failure::Interrupted);
            }
        }
    }
}
impl Reading {
    /// A compact Home label; unavailable values never become zero capacity.
    pub fn home_label(&self) -> String {
        match self {
            Self::Ready(c) => fm_settings::localization::format("{} 可用 / {}{}", &[("0", bytes(c.free_bytes)),
                ("1", bytes(c.total_bytes)), ("2", if c.quota_limited { fm_settings::localization::tr("（用户额度）").into() } else { String::new() })]),
            _ => self.label(),
        }
    }
    /// Zero/zero only hides the shared bar for unknown values; it is never displayed as data.
    pub fn bar(&self) -> (u64, u64) {
        match self {
            Self::Ready(c) => (c.used_bytes, c.total_bytes),
            _ => (0, 0),
        }
    }
    pub fn compact_label(&self)->String {
        match self {
            Self::Ready(c)=>fm_settings::localization::format("{} / {} · 已用{}", &[("0", format!("{}", bytes(c.used_bytes))), ("1", format!("{}", bytes(c.total_bytes))), ("2", format!("{}", if c.quota_limited {fm_settings::localization::tr("（用户额度）")} else {""}))]),
            _=>self.label(),
        }
    }
    pub fn label(&self) -> String {
        match self {
            Self::Pending => fm_settings::localization::tr("正在读取容量…").into(),
            Self::Ready(c) => fm_settings::localization::format("{} {}\n剩余 {} · 已用 {}", &[("0", format!("{}", if c.quota_limited {
                    fm_settings::localization::tr("当前用户额度")
                } else {
                    fm_settings::localization::tr("总容量")
                })), ("1", format!("{}", bytes(c.total_bytes))), ("2", format!("{}", bytes(c.free_bytes))), ("3", format!("{}", bytes(c.used_bytes)))]),
            Self::Unavailable(error) => match error {
                Failure::NotReady => fm_settings::localization::tr("驱动器未就绪，容量暂不可用").into(),
                Failure::AccessDenied => fm_settings::localization::tr("无权读取容量").into(),
                Failure::Offline => fm_settings::localization::tr("驱动器不可用或已断开").into(),
                Failure::InvalidData => fm_settings::localization::tr("未取得有效容量数据").into(),
                Failure::Interrupted => fm_settings::localization::tr("容量读取未完成，请刷新重试").into(),
                Failure::Windows(code) => fm_settings::localization::format("无法读取容量（错误 {code}）", &[("code", format!("{}", code))]),
            },
        }
    }
}
fn bytes(value: u64) -> String {
    const UNITS: [&str; 7] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"];
    let mut unit = 0;
    let mut scaled = value as f64;
    while scaled >= 1024. && unit < UNITS.len() - 1 {
        scaled /= 1024.;
        unit += 1;
    }
    if unit == 0 {
        format!("{value} B")
    } else {
        format!("{scaled:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample() -> Capacity {
        Capacity {
            total_bytes: 1024,
            free_bytes: 256,
            used_bytes: 768,
            quota_limited: false,
        }
    }
    #[test]
    fn partial_results_and_errors_are_independent_and_refresh_rejects_stale_results() {
        let a = PathBuf::from(r"C:\");
        let b = PathBuf::from(r"D:\");
        let mut snapshot = Snapshot::default();
        snapshot.begin(1, vec![a.clone(), b.clone()]);
        snapshot.apply(1, &b, Err(Failure::NotReady));
        assert_eq!(snapshot.drives[0].reading, Reading::Pending);
        assert_eq!(
            snapshot.drives[1].reading,
            Reading::Unavailable(Failure::NotReady)
        );
        snapshot.apply(1, &a, Ok(sample()));
        assert_eq!(snapshot.drives[0].reading, Reading::Ready(sample()));
        snapshot.begin(2, vec![b.clone()]);
        snapshot.apply(1, &b, Ok(sample()));
        snapshot.finish(1);
        assert_eq!(snapshot.drives[0].reading, Reading::Pending);
        snapshot.apply(2, &a, Ok(sample()));
        assert_eq!(snapshot.drives.len(), 1);
        snapshot.finish(2);
        assert_eq!(
            snapshot.drives[0].reading,
            Reading::Unavailable(Failure::Interrupted)
        );
    }
    #[test]
    fn unavailable_values_never_display_a_fake_percentage_or_zero_capacity() {
        for reading in [
            Reading::Pending,
            Reading::Unavailable(Failure::NotReady),
            Reading::Unavailable(Failure::AccessDenied),
            Reading::Unavailable(Failure::Offline),
            Reading::Unavailable(Failure::InvalidData),
            Reading::Unavailable(Failure::Interrupted),
            Reading::Unavailable(Failure::Windows(999)),
        ] {
            assert_eq!(reading.bar(), (0, 0));
            assert!(!reading.label().contains("0 B"));
            assert!(!reading.label().contains('%'));
        }
        let reading = Reading::Ready(sample());
        assert_eq!(reading.bar(), (768, 1024));
        assert_eq!(reading.label(), "总容量 1.0 KiB\n剩余 256 B · 已用 768 B");
        assert_eq!(bytes(u64::MAX), "16.0 EiB");
        let mut quota = sample();
        quota.quota_limited = true;
        assert!(Reading::Ready(quota).label().starts_with("当前用户额度"));
    }
}
