<h1 align="center"><img src="crates/desktop/assets/brand.png" width="34" alt=""> FilesMate</h1>

<p align="center"><strong>English</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a></p>

<p align="center">An open-source file manager for Windows 11 x64, built with Rust.</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261214.polish395/FilesMate-Rust-Polish395-Upgrade-x64.exe">Installer</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261214.polish395/FilesMate-Polish395-Portable-x64.zip">Portable ZIP</a> ·
  <a href="release-notes/0.1.0-test-beta.20261214.polish395.md#english">What’s new</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">Releases</a> ·
  <a href="#download-and-build">Build</a>
</p>

<table align="center">
  <tr>
    <td width="340" align="center" valign="top"><strong><a href="#folder-tabs-and-split-panes">Tabs &amp; panes</a></strong><br>Keep tabs in up to three panes</td>
    <td width="340" align="center" valign="top"><strong><a href="#global-search-and-launcher">Search &amp; launcher</a></strong><br>Find files, apps and text</td>
    <td width="340" align="center" valign="top"><strong><a href="#work-with-files">Preview &amp; tools</a></strong><br>Preview media, rename in bulk</td>
  </tr>
  <tr>
    <td width="340" align="center" valign="top"><strong><a href="#file-transfer">File transfer</a></strong><br>Share over LAN or by QR code</td>
    <td width="340" align="center" valign="top"><strong><a href="#collection-and-remote-transfers">Collection &amp; remote files</a></strong><br>Group files or browse via SFTP</td>
    <td width="340" align="center" valign="top"><strong><a href="#compare-files-and-undo-replacements">Compare &amp; undo</a></strong><br>View text changes side by side</td>
  </tr>
  <tr>
    <td width="340" align="center" valign="top"><strong><a href="#menus-bookmarks-and-tags">Menus &amp; tags</a></strong><br>Arrange tools and tag files</td>
    <td width="340" align="center" valign="top"><strong><a href="#skins">Built-in skins</a></strong><br>Four skins in light and dark</td>
    <td width="340" align="center" valign="top"><strong><a href="#settings-and-migration">Settings &amp; backup</a></strong><br>Move your setup to a new PC</td>
  </tr>
</table>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en-US/advanced-tabs-dark.png">
  <img src="docs/screenshots/en-US/advanced-tabs.png" width="100%" alt="Projects and Library side by side, each with its own pinned folder tab">
</picture>

## Folder tabs and split panes

Switch projects on the left and keep reference material open on the right. Enable **Advanced tabs** in **Settings → General → Windows and tabs** for separate folder tabs in a two- or three-pane layout. Give the top tab and each pane’s tabs their own names. FilesMate remembers those names when it restores the session.

- **Pin a folder.** Pinned tabs stay first and return to their own pane when you reopen it. Opening another folder from a pinned tab creates a new tab. Hold <kbd>Ctrl</kbd> as you open any folder to do the same.
- **Duplicate or move a tab.** Double-click a blank spot on a pane’s tab strip to duplicate its current folder tab. Drag ordinary tabs between panes or windows. Hover over a tab while dragging to switch to it.
- **Switch and reopen tabs.** Use <kbd>Ctrl+1</kbd> through <kbd>Ctrl+8</kbd> for the first eight top tabs and <kbd>Ctrl+9</kbd> for the last. Home has separate switches for **Most recently used** and **Recently closed**. Select a closed tab to reopen it.

<table>
<tr>
<td width="50%" valign="top">

**Tab strip menu**

<a href="docs/screenshots/en-US/tab-context-menu.png"><img src="docs/screenshots/en-US/tab-context-menu.png" alt="Tab and window commands in the top tab strip context menu" width="100%"></a>

Right-click a tab to pin it, rename it or restore its default name. Right-click beyond the plus button for tab and window commands, including closing unpinned tabs idle for at least five minutes.

</td>
<td width="50%" valign="top">

**Address bar and navigation**

<a href="docs/screenshots/en-US/address-bar.png"><img src="docs/screenshots/en-US/address-bar.png" alt="Address bar and navigation" width="100%"></a>

Press <kbd>Ctrl+L</kbd> to edit the full path or paste a location. Use the mouse side buttons to go back and forward in the active pane. You can also enable a double-click on empty space to go up one level.

</td>
</tr>
</table>

## Global search and launcher

Remember a sentence but forgot the filename? Search document text, filenames or both. Global search highlights matching passages in supported documents so you can pick the right result before opening it.

<a href="docs/screenshots/en-US/global-search.png"><img src="docs/screenshots/en-US/global-search.png" alt="Global search with filename matches and highlighted excerpts from matching documents" width="100%"></a>

**Local drives and NAS.** The file manager and launcher share an NTFS filename index and a local content index. They reuse indexed text across queries and restarts. You can search indexed filenames on SMB shares and mapped drives while offline. FilesMate checks the actual path when you open a result.

**Launcher.** Press <kbd>Alt+Space</kbd> to find files, document text and installed apps. Press <kbd>Enter</kbd> to open the selected result or <kbd>Space</kbd> to preview a supported file. With nothing selected, both keys act on the first result.

<p align="center"><a href="docs/screenshots/en-US/launcher-search.png"><img src="docs/screenshots/en-US/launcher-search.png" alt="Launcher search results with the Space key hint for Quick Preview" width="530"></a></p>

<table>
<tr>
<td width="50%" valign="top">

**Command palette**

<a href="docs/screenshots/en-US/command-palette.png"><img src="docs/screenshots/en-US/command-palette.png" alt="Command palette" width="100%"></a>

Press <kbd>Ctrl+K</kbd> and type an action. Open a terminal in the current folder, copy a full path, switch layouts or calculate a checksum.

</td>
<td width="50%" valign="top">

**Go to a folder**

<a href="docs/screenshots/en-US/quick-jump.png"><img src="docs/screenshots/en-US/quick-jump.png" alt="Go to a folder" width="100%"></a>

Press <kbd>Ctrl+J</kbd> to find frequent folders. Filter by `#tag` or `@bookmark`. Press <kbd>Enter</kbd> to go there or <kbd>Ctrl+Enter</kbd> to open a new tab.

</td>
</tr>
</table>

## File transfer

In **Settings → Devices & Transfer**, turn on **Enable Cross-Device Transfer** and select **Open Transfer Hub**. Pin the window on top to drag in files from different folders.

<table>
<tr>
  <th width="50%">Send over the local network</th>
  <th width="50%">Share with a phone</th>
</tr>
<tr>
  <td align="center"><a href="docs/screenshots/en-US/quick-transfer.png"><img src="docs/screenshots/en-US/quick-transfer.png" alt="The Transfer Hub with three travel files ready to send to Studio and a list of FilesMate and LocalSend devices" width="320"></a></td>
  <td align="center"><a href="docs/screenshots/en-US/qr-transfer.png"><img src="docs/screenshots/en-US/qr-transfer.png" alt="The QR tab with two files for download and a message from a phone. The code is for illustration only." width="320"></a></td>
</tr>
<tr>
<td valign="top">

Select one or more FilesMate or LocalSend devices, then drop in files or folders. Choose **Ask every time** to review the list and destination before clicking **Send now**.

</td>
<td valign="top">

Connect your phone to the same network and scan the QR code in your Transfer Hub. Use the browser to upload photos, download files or exchange text and links. No mobile app is required.

</td>
</tr>
</table>

Add more files on your PC and the page on your phone updates without another scan. Transfer cards show progress. Check **Operation history** for the results.

## Skins

<table>
<tr>
  <th width="50%">Mist Blue</th>
  <th width="50%">Warm Paper</th>
</tr>
<tr>
  <td align="center"><a href="docs/screenshots/en-US/skin-mist-blue-light.png"><img src="docs/screenshots/en-US/skin-mist-blue-light.png" alt="FilesMate · Mist Blue · Light" width="340"></a></td>
  <td align="center"><a href="docs/screenshots/en-US/skin-warm-paper-light.png"><img src="docs/screenshots/en-US/skin-warm-paper-light.png" alt="FilesMate · Warm Paper · Light" width="340"></a></td>
</tr>
<tr>
  <th>Grove</th>
  <th>Windows 11</th>
</tr>
<tr>
  <td align="center"><a href="docs/screenshots/en-US/skin-grove-dark.png"><img src="docs/screenshots/en-US/skin-grove-dark.png" alt="FilesMate · Grove · Dark" width="340"></a></td>
  <td align="center"><a href="docs/screenshots/en-US/skin-explorer-dark.png"><img src="docs/screenshots/en-US/skin-explorer-dark.png" alt="FilesMate · Windows 11 · Dark" width="340"></a></td>
</tr>
</table>

Change skins in **Settings → Appearance**.

## Work with files

<table>
<tr>
<td width="50%" valign="top">

**Quick Preview**

<a href="docs/screenshots/en-US/quick-preview.png"><img src="docs/screenshots/en-US/quick-preview.png" alt="A rendered Markdown document with an outline in Quick Preview" width="100%"></a>

Press <kbd>Space</kbd> to preview documents, images, audio and video. Use the outline to navigate Markdown or the thumbnails to move through a PDF. Press <kbd>Alt+P</kbd> for the preview pane.

</td>
<td width="50%" valign="top">

**Batch rename**

<a href="docs/screenshots/en-US/batch-rename.png"><img src="docs/screenshots/en-US/batch-rename.png" alt="Original filenames and proposed numbered names in the batch rename panel" width="100%"></a>

Set the numbering and naming rules, then compare each original filename with its proposed replacement before applying the changes.

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Find locking processes**

<a href="docs/screenshots/en-US/lock-owners.png"><img src="docs/screenshots/en-US/lock-owners.png" alt="An expanded locking process and its open paths" width="100%"></a>

When a file will not move or delete, see which processes have it open. Expand a process to inspect file and folder paths before requesting a lock release.

</td>
<td width="50%" valign="top">

**Tree view**

<a href="docs/screenshots/en-US/tree-view.png"><img src="docs/screenshots/en-US/tree-view.png" alt="A nested folder tree with continuous guide lines" width="100%"></a>

Expand nested folders in the file list without losing your place. Turn the guide lines between levels on or off in settings.

</td>
</tr>
</table>

- **Images and media.** Scroll to switch images in a folder, skipping other file types. Hold <kbd>Ctrl</kbd> and scroll to zoom. Audio and video previews include a playlist for the current folder.
- **Archives.** Inspect the contents of a ZIP in Quick Preview before choosing where to extract it.
- **Checksums.** Compute MD5, SHA-1, SHA-256 or SHA-512 and compare the result with a value from the publisher.

### Compare files and undo replacements

When a batch copy encounters a matching filename, inspect each conflict and compare the old and new text side by side. Skip, replace or keep both copies. Copying within the same folder creates a numbered duplicate.

<p align="center"><a href="docs/screenshots/en-US/file-conflicts.png"><img src="docs/screenshots/en-US/file-conflicts.png" alt="A same-name conflict showing a batch list and a side-by-side text comparison" width="710"></a></p>

Operation history shows the outcome for each item and lets you undo supported replacements. Tabs saved when you exit stay out of the list of manual closures.

## Collection and remote transfers

<table>
<tr>
<td width="50%" valign="top">

**Collection**

<a href="docs/screenshots/en-US/collection.png"><img src="docs/screenshots/en-US/collection.png" alt="Collection in dark mode with files from Projects and Library" width="100%"></a>

Drag in files from several folders or add the current selection. Go to the destination, select all and copy or move the group. Double-click an item to open it. Removing it from Collection leaves the original in place.

</td>
<td width="50%" valign="top">

**Remote Drawer**

<a href="docs/screenshots/en-US/remote-drawer.png"><img src="docs/screenshots/en-US/remote-drawer.png" alt="Local files next to a WebDAV folder with the remote address menu open" width="100%"></a>

Open a remote pane from Home or a folder. Browse a connected device, WebDAV or SFTP alongside local files. In a narrow pane, type, size and date move below the filename.

</td>
</tr>
</table>

- **Drop targets.** Drop on a highlighted folder to put files inside it. Drop on empty space to use the current directory.
- **Connect a device or server.** Click **+** in the Transfer Hub to add a fixed IP address, WebDAV server or SFTP server. Browse and transfer files in the remote pane.
- **Remote paths.** Right-click the address bar to copy or edit a path, or choose **Paste and go**. Narrow panes shorten the middle of long paths on screen. Copy still gives you the full path.

## Menus, bookmarks, and tags

<table>
<tr>
<td width="50%" valign="top">

**Context menu editor**

<a href="docs/screenshots/en-US/context-menu-editor.png"><img src="docs/screenshots/en-US/context-menu-editor.png" alt="The context menu editor with commands and submenus" width="100%"></a>

Reorder commands, hide items and group actions in submenus. Open the full Windows context menu for extension commands.

</td>
<td width="50%" valign="top">

**Toolbar layout**

<a href="docs/screenshots/en-US/toolbar-layout.png"><img src="docs/screenshots/en-US/toolbar-layout.png" alt="Toolbar layout" width="100%"></a>

Reorder groups and individual buttons. Preview changes to button labels as you type and keep your preferred commands within reach.

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Bookmarks and history**

<a href="docs/screenshots/en-US/bookmarks.png"><img src="docs/screenshots/en-US/bookmarks.png" alt="Bookmark settings with left-aligned groups and nested folders" width="100%"></a>

Nest bookmark folders and put frequent locations on the bookmark bar. Drag to select a group in bookmarks or access history, or press <kbd>Alt+A</kbd> to select the filtered list.

</td>
<td width="50%" valign="top">

**Tags and icons**

<a href="docs/screenshots/en-US/tag-icons.png"><img src="docs/screenshots/en-US/tag-icons.png" alt="Tags and icons" width="100%"></a>

Organize file tags by category and color. Assign a Kubai line icon to each category to distinguish projects in the sidebar.

</td>
</tr>
</table>

## Settings and migration

<table>
<tr>
<td width="50%" valign="top">

**General settings and search**

<a href="docs/screenshots/en-US/settings-general.png"><img src="docs/screenshots/en-US/settings-general.png" alt="General settings with aligned startup choices and Home switches" width="100%"></a>

Choose where to start, restore a session or change what appears on Home. Settings search shows each match with its category. Select a result to jump straight to the control.

</td>
<td width="50%" valign="top">

**Export and import a profile**

<a href="docs/screenshots/en-US/profile-backup.png"><img src="docs/screenshots/en-US/profile-backup.png" alt="Export and import a profile" width="100%"></a>

Open **Settings → Files and folders → Backup and safety** to export your profile. Restore preferences, bookmarks, file tags, pane layouts, skins and history on another PC.

</td>
</tr>
</table>

**System file dialog helper.** Use FilesMate for Open, Save As and folder selection in supported apps. The helper carries over the starting location and file type filters. You can switch back to the Windows dialog.

**Backup before import.** FilesMate saves a copy of the current profile first. Sign-in credentials, device pairings and Windows permissions stay on each PC.

## Download and build

FilesMate runs on **Windows 11 x64**.

- **Installer** · Run the Windows x64 `.exe` attached to the release.
- **Portable** · Extract `*-Portable-x64.zip` to a writable folder and open `filesmate-rust.exe`. Settings and the search index stay in the adjacent `FilesMateData` folder.

FilesMate is written in Rust and uses GPUI for GPU-accelerated rendering.

[Download the latest release](https://github.com/DieDust/FilesMate/releases/latest) · [Build from source](docs/build.md) · [Release notes](release-notes/0.1.0-test-beta.20261214.polish395.md#english)

## Credits

The tag picker includes 1,285 Kubai line icons. Their individual SVG sources and MIT license are included in the repository.

[Tag icon sources and license](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md) · [Contributing](CONTRIBUTING.md) · [Report an issue](https://github.com/DieDust/FilesMate/issues)
