# FilesMate

**English** · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md)

FilesMate is an open-source file manager for Windows 11 x64 and an alternative to Windows File Explorer. Built in Rust with GPU-accelerated GPUI, it supports tabs, dual-pane browsing, and an expandable folder tree. Find files with the NTFS filename index, search inside supported documents, or use Quick Preview and batch rename.

## Skins

| Mist Blue · Light | Warm Paper · Light |
| :--- | :--- |
| <a href="docs/screenshots/en-US/skin-mist-blue-light.png"><img src="docs/screenshots/en-US/skin-mist-blue-light.png" alt="FilesMate in the Mist Blue light skin" width="340"></a> | <a href="docs/screenshots/en-US/skin-warm-paper-light.png"><img src="docs/screenshots/en-US/skin-warm-paper-light.png" alt="FilesMate in the Warm Paper light skin" width="340"></a> |
| **Mist Blue · Dark** | **Warm Paper · Dark** |
| <a href="docs/screenshots/en-US/skin-mist-blue-dark.png"><img src="docs/screenshots/en-US/skin-mist-blue-dark.png" alt="FilesMate in the Mist Blue dark skin" width="340"></a> | <a href="docs/screenshots/en-US/skin-warm-paper-dark.png"><img src="docs/screenshots/en-US/skin-warm-paper-dark.png" alt="FilesMate in the Warm Paper dark skin" width="340"></a> |

… More skins and custom colors in **Settings → Appearance**.

## Browse and search

<table>
<tr><th colspan="2" align="left">Tabs and split panes</th></tr>
<tr><td colspan="2"><a href="docs/screenshots/en-US/split-panes.png"><img src="docs/screenshots/en-US/split-panes-wide.png" alt="Two folders open side by side in FilesMate" width="702"></a></td></tr>
<tr><td colspan="2">Browse two folders side by side and move tabs between windows.</td></tr>
<tr><th width="340" align="left">Editable address bar</th><th width="340" align="left">Global search</th></tr>
<tr><td width="340"><a href="docs/screenshots/en-US/address-bar.png"><img src="docs/screenshots/en-US/address-bar.png" alt="The full path selected for editing in the address bar" width="340"></a></td><td width="340"><a href="docs/screenshots/en-US/global-search.png"><img src="docs/screenshots/en-US/global-search.png" alt="The launcher showing indexed filename matches" width="340"></a></td></tr>
<tr><td width="340">Press <kbd>Ctrl+L</kbd> to edit the path or paste a new location.</td><td width="340">Press <kbd>Alt+Space</kbd> to find indexed filenames, or search document contents from the full search page.</td></tr>
</table>

## Customize your workspace

| Editable context menu | Customizable toolbar |
| :--- | :--- |
| <a href="docs/screenshots/en-US/context-menu-editor.png"><img src="docs/screenshots/en-US/context-menu-editor.png" alt="The context menu editor with command and submenu columns" width="340"></a> | <a href="docs/screenshots/en-US/toolbar-layout.png"><img src="docs/screenshots/en-US/toolbar-layout.png" alt="The toolbar editor showing a preview and command groups" width="340"></a> |
| Reorder commands, hide entries, and arrange submenus. | Reorder toolbar groups and edit button labels with a live preview. |
| **Bookmarks** | **Tags and icons** |
| <a href="docs/screenshots/en-US/bookmarks.png"><img src="docs/screenshots/en-US/bookmarks.png" alt="Bookmark groups in FilesMate settings" width="340"></a> | <a href="docs/screenshots/en-US/tag-icons.png"><img src="docs/screenshots/en-US/tag-icons.png" alt="The tag icon picker filled with Kubai icons" width="340"></a> |
| Group frequently used folders and add them to the bookmark bar. | Group tags by type and choose a Kubai line icon for each type. |

## Work with files

| Quick Preview | Batch rename |
| :--- | :--- |
| <a href="docs/screenshots/en-US/quick-preview.png"><img src="docs/screenshots/en-US/quick-preview.png" alt="A rendered Markdown document with an outline in Quick Preview" width="340"></a> | <a href="docs/screenshots/en-US/batch-rename.png"><img src="docs/screenshots/en-US/batch-rename.png" alt="Original filenames and proposed numbered names in the batch rename panel" width="340"></a> |
| Press **Space** to preview supported documents, images, and audio. | Preview sequence numbers and naming rules before renaming the selected files. |
| **Find locking processes** | **Tree view** |
| <a href="docs/screenshots/en-US/lock-owners.png"><img src="docs/screenshots/en-US/lock-owners.png" alt="An expanded locking process and its open paths" width="340"></a> | <a href="docs/screenshots/en-US/tree-view.png"><img src="docs/screenshots/en-US/tree-view.png" alt="A nested folder tree with continuous guide lines" width="340"></a> |
| See which processes are using a file or folder and request a lock release. | Expand folders in place and choose whether to show their guide lines. |

## Download and build

FilesMate runs on **Windows 11 x64**.

- **Installer** · Run the Windows x64 `.exe` attached to the release.
- **Portable** · Extract `*-Portable-x64.zip` to a writable folder and open `filesmate-rust.exe`. Settings and the search index stay in the adjacent `FilesMateData` folder.

[Download the latest release](https://github.com/DieDust/FilesMate/releases/latest) · [Build from source](docs/build.md) · [Release notes](release-notes/0.1.0-test-beta.20261203.polish279.md#english)

## Credits

The tag picker includes 1,285 Kubai line icons. Their individual SVG sources and MIT license are included in the repository.

[Tag icon sources and license](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md) · [Contributing](CONTRIBUTING.md) · [Report an issue](https://github.com/DieDust/FilesMate/issues)
