//! Cached Home capacity presentation. No filesystem queries or GPUI dependencies.
use fm_platform_windows::shell_commands::features::home::capacity::{Capacity, Failure};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    Pending,
    Ready(Capacity),
    Unavailable(Failure),
    Network(Link),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Disconnected,
    TimedOut,
    Denied,
    Unreachable,
    Connected,
}

impl Link {
    // These codes describe opening the mapped root. A missing child directory,
    // cancelled navigation or a slow server must not diagnose a lost mapping.
    fn from_error(code: Option<i32>) -> Option<Self> {
        match code {
            Some(995 | 1223) => None,
            Some(5 | 65 | 86 | 1219 | 1244 | 1326 | 1385 | 1909) => Some(Self::Denied),
            Some(121 | 1460 | 10060) => Some(Self::TimedOut),
            Some(2 | 3 | 15 | 51 | 53 | 54 | 55 | 59 | 64 | 67 | 1201 | 1203 | 1222 |
                1225 | 1229 | 1231 | 1232 | 1233 | 1236 | 2250 | 10050 | 10051 | 10053 |
                10054 | 10061 | 10064 | 10065) => Some(Self::Disconnected),
            _ => Some(Self::Unreachable),
        }
    }

    pub(super) fn label(self) -> &'static str {
        fm_settings::localization::tr(match self {
            Self::Disconnected => "drive.link.offline",
            Self::TimedOut => "drive.link.timeout",
            Self::Denied => "drive.link.denied",
            Self::Unreachable => "drive.link.failed",
            Self::Connected => "已连接",
        })
    }
}
#[derive(Clone, Debug)]
pub struct Drive {
    pub path: PathBuf,
    pub reading: Reading,
    pub eject: Option<fm_platform_windows::shell_commands::features::home::eject::Target>,
    network_path: Option<String>,
    pub(super) mapped: bool,
    // An old capacity scan can finish well after a failed open or a reconnect.
    open_revision: u64,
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
                if let Some(old) = previous.iter().find(|drive| drive.path == path) {
                    let mut drive = old.clone();
                    if !drive.mapped && !matches!(drive.reading, Reading::Ready(_)) {
                        drive.reading = Reading::Pending;
                    }
                    drive
                } else {
                    Drive { path, reading: Reading::Pending, eject: None, network_path: None, mapped: false, open_revision: 0 }
                }
            })
            .collect();
    }
    pub(super) fn revision(&self, path: &Path) -> Option<u64> {
        self.drives.iter().find(|drive| drive.path == path).map(|drive| drive.open_revision)
    }

    pub(super) fn apply_probe(&mut self, generation: u64, path: &Path, revision: u64, result: Result<Capacity, Failure>) {
        if self.revision(path) == Some(revision) {
            self.apply(generation, path, result);
        }
    }

    pub(super) fn opened(&mut self, path: &Path, result: Result<(), Option<i32>>) -> Option<Link> {
        let letter = crate::chrome_ui::drive_identity::root_letter(path)?;
        let drive = self.drives.iter_mut().find(|drive| {
            drive.mapped && crate::chrome_ui::drive_identity::root_letter(&drive.path) == Some(letter)
        })?;
        let state = match result {
            Ok(()) if matches!(drive.reading, Reading::Unavailable(_) | Reading::Network(_))
                && drive.reading != Reading::Network(Link::Connected) => Link::Connected,
            Ok(()) => return None,
            Err(code) => Link::from_error(code)?,
        };
        drive.open_revision = drive.open_revision.wrapping_add(1);
        drive.reading = Reading::Network(state);
        Some(state)
    }

    pub fn apply(&mut self, generation: u64, path: &Path, result: Result<Capacity, Failure>) {
        if self.generation != generation {
            return;
        }
        if let Some(drive) = self.drives.iter_mut().find(|drive| drive.path == path) {
            drive.reading = match result {
                Ok(value) => Reading::Ready(value),
                Err(Failure::Offline) if drive.mapped => Reading::Network(Link::Disconnected),
                Err(Failure::Windows(code)) if drive.mapped => Link::from_error(Some(code as i32))
                    .map(Reading::Network).unwrap_or_else(|| drive.reading.clone()),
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
            let mapping = mappings.iter().find(|mapping| mapping.root == drive.path);
            drive.mapped = mapping.is_some();
            drive.network_path = mapping.and_then(|mapping| mapping.unc.clone());
        }
    }

    /// A reconnect can leave the Windows drive-letter bitmask unchanged.
    /// Never probe an unmounted optical/removable drive on a timer.
    pub fn reconnect_paths(&self, opened: Option<&Path>) -> Vec<PathBuf> {
        self.drives.iter().filter(|drive| {
            matches!(drive.reading, Reading::Unavailable(_) | Reading::Network(_)) && match opened {
                Some(path) => crate::sidebar::drive_selection::directory_letter(path)
                    .is_some_and(|l| Some(l) == crate::chrome_ui::drive_identity::root_letter(&drive.path)),
                None => drive.mapped || matches!(drive.reading, Reading::Unavailable(Failure::Offline)),
            }
        }).map(|drive| drive.path.clone()).collect()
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
            Self::Network(link) => link.label().into(),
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
    fn mapped_drive_click_supersedes_capacity_until_a_fresh_probe() {
        let net = PathBuf::from(r"Z:\");
        let local = PathBuf::from(r"C:\");
        let mut cache = Snapshot::default();
        cache.begin(1, vec![net.clone(), local.clone()]);
        cache.apply_network_names(1, vec![fm_platform_windows::shell_commands::features::home::NetworkDrive {
            root: net.clone(), unc: Some(r"\\server\share".to_owned()), connected: true,
        }]);
        cache.apply(1, &net, Ok(sample()));
        let stale = cache.revision(&net).unwrap();
        assert_eq!(cache.opened(&local, Err(Some(53))), None);
        assert_eq!(cache.opened(Path::new(r"Z:\gone"), Err(Some(3))), None);
        assert_eq!(cache.opened(&net, Err(Some(1223))), None);
        assert_eq!(cache.drives[0].reading, Reading::Ready(sample()));
        assert_eq!(cache.opened(Path::new(r"z:\"), Err(Some(53))), Some(Link::Disconnected));
        cache.apply_probe(1, &net, stale, Ok(sample()));
        assert_eq!(cache.drives[0].reading, Reading::Network(Link::Disconnected));
        assert_eq!(cache.drives[0].reading.bar(), (0, 0));
        assert_eq!(cache.reconnect_paths(None), [net.clone()]);
        let failed = cache.revision(&net).unwrap();
        cache.begin(2, vec![net.clone()]);
        assert!(cache.drives[0].mapped);
        assert_eq!(cache.opened(&net, Ok(())), Some(Link::Connected));
        cache.apply_probe(2, &net, failed, Err(Failure::Offline));
        assert_eq!(cache.drives[0].reading, Reading::Network(Link::Connected));
        let current = cache.revision(&net).unwrap();
        cache.apply_probe(2, &net, current, Ok(sample()));
        assert!(cache.reconnect_paths(None).is_empty());
        assert_eq!(cache.drives[0].reading, Reading::Ready(sample()));
    }

    #[test]
    fn drive_link_distinguishes_refusal_timeout_and_cancellation() {
        for code in [53, 64, 67, 1201, 1231, 1232, 2250] {
            assert_eq!(Link::from_error(Some(code)), Some(Link::Disconnected));
        }
        for code in [5, 65, 1326] {
            assert_eq!(Link::from_error(Some(code)), Some(Link::Denied));
        }
        assert_eq!(Link::from_error(Some(1460)), Some(Link::TimedOut));
        assert_eq!(Link::from_error(Some(121)), Some(Link::TimedOut));
        assert_eq!(Link::from_error(None), Some(Link::Unreachable));
        assert_eq!(Link::from_error(Some(995)), None);
    }

    #[test]
    fn same_letter_reconnect_ignores_old_failures_and_unrelated_drives() {
        let net = PathBuf::from(r"Z:\");
        let cd = PathBuf::from(r"D:\");
        let mut cache = Snapshot::default();
        cache.begin(1, vec![net.clone(), cd.clone()]);
        cache.apply(1, &net, Err(Failure::Offline));
        cache.apply(1, &cd, Err(Failure::NotReady));
        assert_eq!(cache.reconnect_paths(None), [net.clone()]);
        assert_eq!(cache.reconnect_paths(Some(Path::new(r"z:\docs"))), [net.clone()]);
        assert!(cache.reconnect_paths(Some(Path::new(r"C:\docs"))).is_empty());
        cache.begin(2, vec![net.clone()]);
        cache.apply(2, &net, Ok(sample()));
        cache.apply(1, &net, Err(Failure::Offline));
        assert!(cache.reconnect_paths(None).is_empty());
        assert_eq!(cache.drives[0].reading, Reading::Ready(sample()));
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
