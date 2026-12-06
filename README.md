# FilesMate

**English** · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md)

FilesMate is an open-source file manager for Windows 11 x64 and an alternative to File Explorer. It is written in Rust and uses GPU-accelerated GPUI.

## Folder tabs and split panes

Turn on **Advanced tabs** in **Settings → General → Windows and tabs** to give each split pane its own folder tabs. Pinned folder tabs stay first in their pane and return to the same pane when you reopen it. Opening another folder from a pinned tab creates a new tab.

<a href="docs/screenshots/en-US/advanced-tabs.png"><img src="docs/screenshots/en-US/advanced-tabs.png" alt="Side-by-side panes with separate folder tab strips and pinned tabs" width="702"></a>

Double-click empty space in a pane’s tab strip to duplicate its current folder tab. Add <kbd>Ctrl</kbd> to your usual folder-opening gesture to open a new tab. Drag ordinary tabs between windows to move them.

## Global search and launcher

Search by file name, document contents, or both. Global search highlights matching passages from supported documents. The file manager and launcher share an NTFS filename index and a local content index. Searches can reuse indexed text across queries and after a restart.

<a href="docs/screenshots/en-US/global-search.png"><img src="docs/screenshots/en-US/global-search.png" alt="Global search with filename matches and highlighted excerpts from matching documents" width="702"></a>

Press <kbd>Alt+Space</kbd> to find files, document text, and installed apps in the launcher. <kbd>Enter</kbd> opens the first or selected result. <kbd>Space</kbd> previews the first or selected file when the format is supported.

<a href="docs/screenshots/en-US/launcher-search.png"><img src="docs/screenshots/en-US/launcher-search.png" alt="Launcher search results with the Space key hint for Quick Preview" width="480"></a>

## Menus, bookmarks, and settings

| Context menu editor | Tab strip menu |
| :--- | :--- |
| <a href="docs/screenshots/en-US/context-menu-editor.png"><img src="docs/screenshots/en-US/context-menu-editor.png" alt="The context menu editor with commands and submenus" width="340"></a> | <a href="docs/screenshots/en-US/tab-context-menu.png"><img src="docs/screenshots/en-US/tab-context-menu.png" alt="Tab and window commands in the top tab strip context menu" width="340"></a> |
| Reorder or hide commands and organize submenus. | Right-click a tab to pin it. The menu after the **+** button groups tab and window commands and can close unpinned tabs idle for at least five minutes. |
| **Bookmarks** | **General settings and search** |
| <a href="docs/screenshots/en-US/bookmarks.png"><img src="docs/screenshots/en-US/bookmarks.png" alt="Bookmark settings with left-aligned groups and nested folders" width="340"></a> | <a href="docs/screenshots/en-US/settings-general.png"><img src="docs/screenshots/en-US/settings-general.png" alt="General settings with aligned startup choices and Home switches" width="340"></a> |
| Nest bookmark folders and keep frequent locations on the bookmark bar. Drag to box-select in bookmarks or access history. Press <kbd>Alt+A</kbd> to select the filtered list. | Startup and Home controls are aligned. Settings search shows each match with its category and jumps to the control when selected. |

- Reorder toolbar groups and edit button labels with a live preview. [Toolbar layout](docs/screenshots/en-US/toolbar-layout.png)
- Group tags by type and choose a Kubai line icon for each type. [Tags and icons](docs/screenshots/en-US/tag-icons.png)
- Press <kbd>Ctrl+L</kbd> to edit the full path or paste a location. [Address bar](docs/screenshots/en-US/address-bar.png)

## Skins

| Mist Blue · Light | Warm Paper · Light |
| :--- | :--- |
| <a href="docs/screenshots/en-US/skin-mist-blue-light.png"><img src="docs/screenshots/en-US/skin-mist-blue-light.png" alt="FilesMate in the Mist Blue light skin" width="340"></a> | <a href="docs/screenshots/en-US/skin-warm-paper-light.png"><img src="docs/screenshots/en-US/skin-warm-paper-light.png" alt="FilesMate in the Warm Paper light skin" width="340"></a> |
| **Mist Blue · Dark** | **Warm Paper · Dark** |
| <a href="docs/screenshots/en-US/skin-mist-blue-dark.png"><img src="docs/screenshots/en-US/skin-mist-blue-dark.png" alt="FilesMate in the Mist Blue dark skin" width="340"></a> | <a href="docs/screenshots/en-US/skin-warm-paper-dark.png"><img src="docs/screenshots/en-US/skin-warm-paper-dark.png" alt="FilesMate in the Warm Paper dark skin" width="340"></a> |

… More skins and custom colors in **Settings → Appearance**.

## Work with files

| Quick Preview | Batch rename |
| :--- | :--- |
| <a href="docs/screenshots/en-US/quick-preview.png"><img src="docs/screenshots/en-US/quick-preview.png" alt="A rendered Markdown document with an outline in Quick Preview" width="340"></a> | <a href="docs/screenshots/en-US/batch-rename.png"><img src="docs/screenshots/en-US/batch-rename.png" alt="Original filenames and proposed numbered names in the batch rename panel" width="340"></a> |
| Press **Space** to preview supported documents, images, and audio. | Preview sequence numbers and naming rules before renaming the selected files. |
| **Find locking processes** | **Tree view** |
| <a href="docs/screenshots/en-US/lock-owners.png"><img src="docs/screenshots/en-US/lock-owners.png" alt="An expanded locking process and its open paths" width="340"></a> | <a href="docs/screenshots/en-US/tree-view.png"><img src="docs/screenshots/en-US/tree-view.png" alt="A nested folder tree with continuous guide lines" width="340"></a> |
| See which processes are using a file or folder and request a lock release. | Expand folders in place and choose whether to show their guide lines. |

Review each same-name item in a batch and compare the old and new versions side by side. Operation history records the result for each item and lets you undo supported replacements.

<a href="docs/screenshots/en-US/file-conflicts.png"><img src="docs/screenshots/en-US/file-conflicts.png" alt="A same-name conflict showing a batch list and a side-by-side text comparison" width="600"></a>

## Download and build

FilesMate runs on **Windows 11 x64**.

- **Installer** · Run the Windows x64 `.exe` attached to the release.
- **Portable** · Extract `*-Portable-x64.zip` to a writable folder and open `filesmate-rust.exe`. Settings and the search index stay in the adjacent `FilesMateData` folder.

[Download the latest release](https://github.com/DieDust/FilesMate/releases/latest) · [Build from source](docs/build.md) · [Release notes](release-notes/0.1.0-test-beta.20261206.polish313.md#english)

## Credits

The tag picker includes 1,285 Kubai line icons. Their individual SVG sources and MIT license are included in the repository.

[Tag icon sources and license](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md) · [Contributing](CONTRIBUTING.md) · [Report an issue](https://github.com/DieDust/FilesMate/issues)
