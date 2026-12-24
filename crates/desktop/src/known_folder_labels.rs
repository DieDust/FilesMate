//! Keep Windows folder captions separate from file identities and operation paths.
use fm_settings::{DefaultPinnedFolder, Pin, Preferences, localization::tr};
use std::{
    path::{Path, PathBuf},
    sync::{OnceLock, RwLock},
};

type Folder = fm_platform_windows::shell_commands::features::known_locations::Folder;

pub(crate) fn platform(folder: DefaultPinnedFolder) -> Folder {
    match folder {
        DefaultPinnedFolder::Desktop => Folder::Desktop,
        DefaultPinnedFolder::Downloads => Folder::Downloads,
        DefaultPinnedFolder::Documents => Folder::Documents,
        DefaultPinnedFolder::Pictures => Folder::Pictures,
        DefaultPinnedFolder::Music => Folder::Music,
        DefaultPinnedFolder::Videos => Folder::Videos,
    }
}

struct Location {
    path: PathBuf,
    key: String,
}

impl Location {
    fn new(path: PathBuf) -> Option<Self> {
        path.is_absolute().then(|| Self {
            key: fm_contracts::path_key(&path),
            path,
        })
    }
}

struct Locations([Option<Location>; 6]);

impl Locations {
    fn read(mut resolve: impl FnMut(DefaultPinnedFolder) -> Option<PathBuf>) -> Self {
        Self(DefaultPinnedFolder::ALL.map(|folder| resolve(folder).and_then(Location::new)))
    }

    fn location(&self, folder: DefaultPinnedFolder) -> Option<&Location> {
        self.0[folder as usize].as_ref()
    }

    fn label(&self, path: &Path) -> Option<DefaultPinnedFolder> {
        path.file_name()?;
        let key = fm_contracts::path_key(path);
        DefaultPinnedFolder::ALL
            .into_iter()
            .find(|&folder| self.location(folder).is_some_and(|p| p.key == key))
    }
}

fn locations() -> &'static RwLock<Locations> {
    static PATHS: OnceLock<RwLock<Locations>> = OnceLock::new();
    PATHS.get_or_init(|| {
        RwLock::new(Locations::read(|folder| {
            platform(folder).registered_path().ok()
        }))
    })
}

pub(crate) fn known_folder(path: &Path) -> Option<DefaultPinnedFolder> {
    locations().read().ok()?.label(path)
}

pub(crate) fn alias(path: &Path) -> Option<&'static str> {
    let folder = known_folder(path)?;
    Some(tr(folder.label()))
}

pub(crate) fn pin_caption(pin: &Pin) -> &str {
    if pin.default_folder.is_none() && !pin.custom_label
        && let Ok(locations) = locations().read()
        && let Some(folder) = inferred_pin_folder(pin, &locations)
    {
        return tr(folder.label());
    }
    pin.display_label()
}

fn inferred_pin_folder(pin: &Pin, locations: &Locations) -> Option<DefaultPinnedFolder> {
    if pin.custom_label { return None; }
    let path = &pin.location()?.path;
    let folder = locations.label(path)?;
    let generated = path.file_name().is_some_and(|name| name == pin.label.as_str())
        || fm_settings::localization::is_text(folder.label(), &pin.label);
    generated.then_some(folder)
}

pub(crate) fn caption(path: &Path) -> String {
    alias(path).map(str::to_owned).unwrap_or_else(|| {
        path.file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned()
    })
}

pub(crate) fn entry_name_and_folder(entry: &fm_contracts::Entry) -> (&str, Option<DefaultPinnedFolder>) {
    if entry.is_dir && !entry.is_link && let Some(folder) = known_folder(&entry.file.path) {
        return (tr(folder.label()), Some(folder));
    }
    (&entry.name, None)
}

pub(crate) fn entry_name(entry: &fm_contracts::Entry) -> &str {
    entry_name_and_folder(entry).0
}

pub(crate) fn current_path(folder: DefaultPinnedFolder) -> Result<PathBuf, String> {
    let path = platform(folder).registered_path()?;
    if let Ok(mut paths) = locations().write() {
        paths.0[folder as usize] = Location::new(path.clone());
    }
    Ok(path)
}

/// An existing default pin follows Windows redirection; custom labels and pins are user-owned.
pub(crate) fn rebind_pins(prefs: &mut Preferences) -> bool {
    let Ok(locations) = locations().read() else {
        return false;
    };
    let nav = &mut prefs.navigation;
    let pins = nav
        .pins
        .iter_mut()
        .chain(nav.bookmarks.iter_mut().flatten());
    let mut changed = false;
    for pin in pins {
        changed |= rebind(pin, &locations, |path| {
            fm_platform_windows::inspect(path)
                .ok()
                .filter(|entry| entry.is_dir)
                .map(|entry| entry.file)
        });
    }
    changed
}

fn rebind(
    pin: &mut Pin,
    locations: &Locations,
    locate: impl FnOnce(&Path) -> Option<fm_contracts::LocatedFile>,
) -> bool {
    let Some(location) = pin
        .default_folder
        .and_then(|folder| locations.location(folder))
    else {
        return false;
    };
    if pin.location().is_some_and(|file| location.key == fm_contracts::path_key(&file.path)) {
        return false;
    }
    let Some(directory) = locate(&location.path) else {
        return false;
    };
    pin.target = fm_settings::BookmarkTarget::Local { directory };
    pin.unavailable = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use fm_contracts::{FileId, LocatedFile};

    #[test]
    fn localizes_legacy_known_folder_fallbacks_without_translating_custom_names() {
        let path = PathBuf::from(r"D:\Windowsdata\2");
        let paths = Locations::read(|kind| (kind == DefaultPinnedFolder::Downloads).then(|| path.clone()));
        let mut pin: Pin = serde_json::from_value(serde_json::json!({
            "id": 7, "label": "Downloads", "directory": { "id": { "volume": 1, "object": 2 }, "path": path },
        })).unwrap();
        let kind = inferred_pin_folder(&pin, &paths).unwrap();
        assert_eq!(fm_settings::localization::text(fm_settings::localization::Language::ZhCn, kind.label()), "下载");
        assert_eq!(fm_settings::localization::text(fm_settings::localization::Language::En, kind.label()), "Downloads");
        pin.label = "2".into();
        assert_eq!(inferred_pin_folder(&pin, &paths), Some(kind));
        pin.label = "My attachments".into();
        assert_eq!(inferred_pin_folder(&pin, &paths), None);
        pin.label = "Downloads".into();
        pin.custom_label = true;
        assert_eq!(inferred_pin_folder(&pin, &paths), None);
        pin.custom_label = false;
        pin.target = fm_settings::BookmarkTarget::Local { directory: LocatedFile { path: PathBuf::from(r"D:\Other\Downloads"), ..pin.location().unwrap().clone() } };
        assert_eq!(inferred_pin_folder(&pin, &paths), None);
    }

    #[test]
    fn redirected_numbered_folder_keeps_a_caption_only_at_its_current_path() {
        let paths = Locations::read(|folder| {
            (folder == DefaultPinnedFolder::Downloads).then(|| PathBuf::from(r"D:\Windowsdata\2"))
        });
        assert_eq!(
            paths.label(Path::new(r"\\?\d:\Windowsdata\2")),
            Some(DefaultPinnedFolder::Downloads)
        );
        assert_eq!(paths.label(Path::new(r"D:\Windowsdata\2\Archive")), None);
        assert_eq!(paths.label(Path::new(r"D:\Other\2")), None);
        assert_eq!(paths.label(Path::new(r"C:\Users\Example\Downloads")), None);
    }

    #[test]
    fn only_default_pins_follow_redirection_and_only_once() {
        let paths = Locations::read(|folder| {
            (folder == DefaultPinnedFolder::Downloads).then(|| PathBuf::from(r"D:\Windowsdata\2"))
        });
        let file = |path: &Path| {
            Some(LocatedFile {
                id: FileId {
                    volume: 1,
                    object: 2,
                },
                path: path.into(),
            })
        };
        let custom = Pin {
            id: 7,
            label: "My files".into(),
            target: fm_settings::BookmarkTarget::Local { directory: file(Path::new(r"C:\Old")).unwrap() },
            unavailable: None,
            default_folder: None,
            custom_label: true,
        };
        assert!(!rebind(&mut custom.clone(), &paths, |_| panic!(
            "custom pin must retain its path"
        )));
        let mut default = Pin {
            default_folder: Some(DefaultPinnedFolder::Downloads),
            custom_label: false,
            ..custom
        };
        assert!(rebind(&mut default, &paths, file));
        assert_eq!(default.location().unwrap().path, Path::new(r"D:\Windowsdata\2"));
        assert_eq!(default.id, 7);
        assert!(!rebind(&mut default, &paths, |_| panic!(
            "unchanged location should not be probed"
        )));
    }
}
