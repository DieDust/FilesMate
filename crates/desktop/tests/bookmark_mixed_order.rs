#[path = "../src/settings_tab/bookmark_folders.rs"]
mod bookmark_folders;

use bookmark_folders::{BookmarkKey, Folders, Item};
use fm_settings::{Pin, Preferences, bookmarks::Surface};

fn example() -> (Preferences, u64, u64) {
    let preferences = serde_json::from_value(serde_json::json!({
        "navigation": {
            "bookmarks": [{"id": 1, "label": "Projects", "directory": {
                "id": {"volume": 123, "object": 456},
                "path": "C:\\Demo\\Projects"
            }}]
        }
    })).unwrap();
    let mut preferences: Preferences = preferences;
    let mut folders = Folders::default();
    let left = folders.add("Assets", None).unwrap();
    let right = folders.add("References", None).unwrap();
    folders.write(&mut preferences);
    (preferences, left, right)
}

fn keys(folders: &Folders, parent: Option<u64>, bar: &[Pin]) -> Vec<BookmarkKey> {
    folders.items(parent, bar).iter().map(Item::key).collect()
}

#[test]
fn bookmark_can_stay_between_two_folders_and_survive_reload() {
    use BookmarkKey::{Bookmark, Folder};
    let (mut preferences, left, right) = example();
    let mut folders = Folders::read(&preferences);
    let bar = preferences.navigation.references(Surface::Bar);
    assert_eq!(keys(&folders, None, bar), [Folder(left), Folder(right), Bookmark(1)]);
    assert!(folders.place_item(None, bar, Bookmark(1), Some((Folder(left), true))));
    assert_eq!(keys(&folders, None, bar), [Folder(left), Bookmark(1), Folder(right)]);
    assert!(!folders.place_item(None, bar, Bookmark(1), Some((Folder(999), false))));
    folders.write(&mut preferences);
    let reopened = Folders::read(&preferences);
    assert_eq!(keys(&reopened, None, preferences.navigation.references(Surface::Bar)),
        [Folder(left), Bookmark(1), Folder(right)]);
    assert_eq!(reopened.location(1), None);
}

#[test]
fn folder_edges_and_into_are_distinct_in_nested_groups() {
    use BookmarkKey::{Bookmark, Folder};
    let (preferences, left, right) = example();
    let bar = preferences.navigation.references(Surface::Bar);
    let mut folders = Folders::read(&preferences);
    assert!(folders.move_folder(right, Some(left), None).unwrap());
    folders.assign(1, Some(left)).unwrap();
    assert!(folders.place_item(Some(left), bar, Bookmark(1), Some((Folder(right), false))));
    assert_eq!(keys(&folders, Some(left), bar), [Bookmark(1), Folder(right)]);
    assert!(!folders.move_folder(left, Some(right), None).unwrap());
    folders.assign(1, Some(right)).unwrap();
    assert_eq!(keys(&folders, Some(left), bar), [Folder(right)]);
    assert_eq!(keys(&folders, Some(right), bar), [Bookmark(1)]);
}

#[test]
fn deleting_a_folder_cascades_and_preserves_legacy_sidebar_references() {
    use BookmarkKey::{Bookmark, Folder};
    let (mut preferences, folder, sibling) = example();
    let mut folders = Folders::read(&preferences);
    let nested = folders.add("Nested", Some(folder)).unwrap();
    let child = folders.add("Child", Some(nested)).unwrap();
    folders.assign(1, Some(child)).unwrap();
    let mut other = preferences.navigation.bookmarks.as_ref().unwrap()[0].clone();
    other.id = 2;
    other.directory.id.object += 1;
    other.directory.path = "C:\\Demo\\Other".into();
    preferences.navigation.pins = preferences.navigation.bookmarks.take().unwrap();
    preferences.navigation.pins.push(other);
    assert!(folders.place_item(None, preferences.navigation.references(Surface::Bar),
        Bookmark(2), Some((Folder(sibling), false))));

    assert!(folders.remove_items(&mut preferences, &[Folder(folder), Folder(nested)].into()));
    preferences.navigation.validate().unwrap();
    let mut reopened = Folders::read(&preferences);
    assert_eq!(keys(&reopened, None, preferences.navigation.references(Surface::Bar)), [Bookmark(2), Folder(sibling)]);
    for id in [folder, nested, child] {
        assert!(!reopened.names.contains_key(&id));
        assert!(reopened.parent(id).is_none());
    }
    assert_eq!(reopened.location(1), None);
    assert_eq!(preferences.navigation.references(Surface::Sidebar).iter().map(|pin| pin.id).collect::<Vec<_>>(), [1, 2]);
    assert!(reopened.add("New folder", None).unwrap() > child);
}
