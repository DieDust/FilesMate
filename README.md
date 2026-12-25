<h1 align="center"><img src="crates/desktop/assets/brand-c.svg" width="34" alt=""> FilesMate</h1>

<p align="center"><strong>English</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a></p>

<p align="center">An open-source file manager for Windows 11 x64, built with Rust.</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261225.polish440/FilesMate-Rust-Polish440-Upgrade-x64.exe">Installer</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261225.polish440/FilesMate-Polish440-Portable-x64.zip">Portable ZIP</a> ·
  <a href="release-notes/0.1.0-test-beta.20261225.polish440.md#english">What’s new</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">Releases</a> ·
  <a href="#download-and-build">Build</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en-US/advanced-tabs-dark.png">
  <img src="docs/screenshots/en-US/advanced-tabs.png" width="100%" alt="FilesMate in Mist Blue with Projects and Library pinned in separate panes and WebDAV and SFTP servers in the sidebar">
</picture>

<table align="center">
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#folder-tabs-and-split-panes">Tabs &amp; panes</a></strong><br>Keep tabs in up to four panes</td>
    <td width="33%" align="center" valign="top"><strong><a href="#global-search-and-launcher">Search &amp; launcher</a></strong><br>Find files, apps and text</td>
    <td width="33%" align="center" valign="top"><strong><a href="#work-with-files">Preview &amp; tools</a></strong><br>Preview media, rename in bulk</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#file-transfer">File transfer</a></strong><br>Share over LAN or by QR code</td>
    <td width="33%" align="center" valign="top"><strong><a href="#collection-and-remote-transfers">Collection &amp; remote files</a></strong><br>Group files or browse via SFTP</td>
    <td width="33%" align="center" valign="top"><strong><a href="#compare-files-and-undo-replacements">Compare &amp; undo</a></strong><br>View text changes side by side</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#menus-bookmarks-and-tags">Menus &amp; tags</a></strong><br>Arrange tools and tag files</td>
    <td width="33%" align="center" valign="top"><strong><a href="#skins">Built-in skins</a></strong><br>Six skins in light and dark</td>
    <td width="33%" align="center" valign="top"><strong><a href="#settings-and-migration">Settings &amp; backup</a></strong><br>Move your setup to a new PC</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#space-analysis">Disk usage</a></strong><br>Find large files by type or folder</td>
    <td width="33%" align="center" valign="top"><strong><a href="#ai-clients">MCP access</a></strong><br>Let an MCP client find files</td>
    <td width="33%" align="center" valign="top"><strong><a href="#git-workspace">Git tools</a></strong><br>Review diffs and stage files</td>
  </tr>
</table>

## Folder tabs and split panes

Switch projects on the left and keep reference material open on the right. Enable **Advanced tabs** in **Settings → General → Windows and tabs** for separate folder tabs in two to four panes. Give the top tab and each pane’s tabs their own names. FilesMate remembers those names when it restores the session.

- **Pin a folder.** Pinned tabs stay first and return to their own pane when you reopen it. Opening another folder from a pinned tab creates a new tab. Hold <kbd>Ctrl</kbd> as you open any folder to do the same.
- **Duplicate or move a tab.** Double-click a blank spot on a pane’s tab strip to duplicate its current folder tab. Drag ordinary tabs between panes or windows. Hover over a tab while dragging to switch to it.
- **Switch and reopen tabs.** Use <kbd>Ctrl+1</kbd> through <kbd>Ctrl+8</kbd> for the first eight top tabs and <kbd>Ctrl+9</kbd> for the last. Home has separate switches for **Most recently used** and **Recently closed**. Select a closed tab to reopen it.

Select a folder name in the top tab to switch panes. The names share one character limit equally. Set it to 0 for automatic sizing. [View the three-pane layout](docs/screenshots/en-US/split-panes-wide.png)

<a href="docs/screenshots/en-US/split-panes.png"><img src="docs/screenshots/en-US/split-panes.png" alt="Four panes in one tab with Research highlighted in blue" width="100%"></a>

<table>
<tr>
  <th width="50%">Tab strip menu</th>
  <th width="50%">Address bar and navigation</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/tab-context-menu.png"><img src="docs/screenshots/en-US/tab-context-menu-detail.png" alt="Tab and window commands in the top tab strip context menu" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/address-bar.png"><img src="docs/screenshots/en-US/address-bar-detail.png" alt="Address bar and navigation" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

Right-click a tab to pin it, rename it or restore its default name. Right-click beyond the plus button for tab and window commands, including closing unpinned tabs idle for at least five minutes.

</td>
<td valign="top">

Press <kbd>Ctrl+L</kbd> to edit the full path or paste a location. Use the mouse side buttons to go back and forward in the active pane. You can also enable a double-click on empty space to go up one level.

Drag files onto a parent folder in the address bar. Files move on the same volume and copy across volumes. Hold <kbd>Ctrl</kbd> to copy or <kbd>Shift</kbd> to move. Cut items appear dimmed until you paste them or press <kbd>Esc</kbd> to cancel.

</td>
</tr>
</table>

## Global search and launcher

Remember a sentence but forgot the filename? Search document text, filenames or both. Global search highlights matching passages in supported documents so you can pick the right result before opening it.

<a href="docs/screenshots/en-US/global-search.png"><img src="docs/screenshots/en-US/global-search.png" alt="Global search with filename matches and highlighted excerpts from matching documents" width="100%"></a>

**Filter search results**  In a folder or global search, open **Filters → Extension** and type `png pdf` to find both formats. Click either or both to apply them. The menu shows your selections. Use **×** to clear the keywords and keep the filters, or **Clear filters** to keep the keywords.

**Switching windows**  Once a global filename search finishes, switching tabs or windows pauses automatic refreshes of the results. Indexing continues. When you return, the list catches up without running a new search for every file change.

**Local drives and NAS.** The file manager and launcher share an NTFS filename index and a local content index. They reuse indexed text across queries and restarts. You can search indexed filenames on SMB shares and mapped drives while offline. FilesMate checks the actual path when you open a result.

**Launcher.** Press <kbd>Alt+Space</kbd> to find files, document text and installed apps. Press <kbd>Enter</kbd> to open the selected result or <kbd>Space</kbd> to preview a supported file. With nothing selected, both keys act on the first result.

<p align="center"><a href="docs/screenshots/en-US/launcher-search.png"><img src="docs/screenshots/en-US/launcher-search.png" alt="Launcher search results with the Space key hint for Quick Preview" width="100%"></a></p>

<table>
<tr>
  <th width="50%">Command palette</th>
  <th width="50%">Go to a folder</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/command-palette.png"><img src="docs/screenshots/en-US/command-palette-detail.png" alt="Command palette" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/quick-jump.png"><img src="docs/screenshots/en-US/quick-jump-detail.png" alt="Go to a folder" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

Press <kbd>Ctrl+K</kbd> and type an action. Open a terminal in the current folder, copy a full path, switch layouts or calculate a checksum.

</td>
<td valign="top">

Press <kbd>Ctrl+J</kbd> to find frequent folders. Filter by `#tag` or `@bookmark`. Press <kbd>Enter</kbd> to go there or <kbd>Ctrl+Enter</kbd> to open a new tab.

</td>
</tr>
</table>

<a id="space-analysis"></a>

## Disk space analyzer

Right-click a drive or folder and choose **Disk space analyzer**. Larger rectangles represent more space. Follow the folder headers down the tree and use the colors to recognize file extensions. Hover for the full path. Double-click to enter a folder or use your preferred opening gesture. Back, Forward and Up work here too.

- **Track down large files.** Compare types first, then open the largest files list. Use <kbd>Ctrl+F</kbd> to filter the results without scanning again. Click an extension in the chart legend to see its files. Use Back to return to the map.
- **Compare sizes.** Widen the list for file and folder counts. On supported volumes, compare logical size with allocated space. Other used space covers data outside the tree, including file system metadata.
- **Work side by side.** Drag the analysis tab into a split pane alongside a destination folder. The updated NTFS service can read the MFT for full drives, while folder scans run in parallel. Press <kbd>Esc</kbd> to cancel.

[![Folder hierarchy, space on disk and extension colors](docs/screenshots/en-US/space-analysis.png)](docs/screenshots/en-US/space-analysis.png)

## File transfer

In **Settings → Devices & Transfer**, turn on **Enable Cross-Device Transfer** and select **Open Transfer Hub**. Pin the window on top to drag in files from different folders.

<table>
<tr>
  <th width="50%">Send over the local network</th>
  <th width="50%">Share with a phone</th>
</tr>
<tr>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/en-US/quick-transfer.png"><img src="docs/screenshots/en-US/quick-transfer.png" alt="The Transfer Hub with three travel files ready to send to Studio and a list of FilesMate and LocalSend devices" width="100%"></a></td>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/en-US/qr-transfer.png"><img src="docs/screenshots/en-US/qr-transfer.png" alt="The QR tab with two files for download and a message from a phone. The code is for illustration only." width="100%"></a></td>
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

Sharing a new selection from the file list replaces the previous batch. To add to it, drag files into the QR window or use the add buttons there. Add more files on your PC and the page on your phone updates without another scan. Transfer cards show progress. Check **Operation history** for the results. For large folders, browse by page, jump to a page number or download all shared files in one ZIP.

## Skins

<table>
<tr>
  <th width="50%">Mist Blue</th>
  <th width="50%">Warm Paper</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/advanced-tabs.png"><img src="docs/screenshots/en-US/skin-mist-blue-detail.png" alt="FilesMate · Mist Blue · Light" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/skin-warm-paper-light.png"><img src="docs/screenshots/en-US/skin-warm-paper-detail.png" alt="FilesMate · Warm Paper · Light" width="100%"></a></td>
</tr>
<tr>
  <th width="50%">Gray</th>
  <th width="50%">Windows 11</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/skin-gray-light.png"><img src="docs/screenshots/en-US/skin-gray-detail.png" alt="FilesMate · Gray · Light" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/skin-explorer-light.png"><img src="docs/screenshots/en-US/skin-explorer-detail.png" alt="FilesMate · Windows 11 · Light" width="100%"></a></td>
</tr>
</table>

Change skins in **Settings → Appearance**. Windows 11 defaults to system icons and remembers your choice. [Windows 11 in dark mode](docs/screenshots/en-US/skin-explorer-dark.png)

## Work with files

**Quick Preview**

Press <kbd>Space</kbd> to preview documents, images, audio and video. Use the outline to navigate Markdown or the thumbnails to move through a PDF. Press <kbd>Alt+P</kbd> for the preview pane.

<a href="docs/screenshots/en-US/quick-preview.png"><img src="docs/screenshots/en-US/quick-preview.png" alt="A rendered Markdown document with an outline in Quick Preview" width="100%"></a>

**Batch rename**

Set the numbering and naming rules, then compare each original filename with its proposed replacement before applying the changes.

<a href="docs/screenshots/en-US/batch-rename.png"><img src="docs/screenshots/en-US/batch-rename.png" alt="Original filenames and proposed numbered names in the batch rename panel" width="100%"></a>

<table>
<tr>
  <th width="50%">Find locking processes</th>
  <th width="50%">Tree view</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/lock-owners.png"><img src="docs/screenshots/en-US/lock-owners.png" alt="An expanded locking process and its open paths" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/en-US/tree-view.png"><img src="docs/screenshots/en-US/tree-view.png" alt="A nested folder tree with continuous guide lines" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

When a file will not move or delete, see which processes have it open. Expand a process to inspect file and folder paths before requesting a lock release.

</td>
<td valign="top">

Expand nested folders in the file list without losing your place. Turn the guide lines between levels on or off in settings.

</td>
</tr>
</table>

- **Images and media.** Scroll to switch images in a folder, skipping other file types. Hold <kbd>Ctrl</kbd> and scroll to zoom. Audio and video previews include a playlist for the current folder.
- **Archives.** Inspect the contents of a ZIP in Quick Preview before choosing where to extract it.
- **Checksums.** Compute MD5, SHA-1, SHA-256 or SHA-512 and compare the result with a value from the publisher.

### Compare files and undo replacements

When a batch copy encounters a matching filename, inspect each conflict and compare the old and new text side by side. Skip, replace or keep both copies. Copying within the same folder creates a numbered duplicate.

<p align="center"><a href="docs/screenshots/en-US/file-conflicts.png"><img src="docs/screenshots/en-US/file-conflicts.png" alt="A same-name conflict showing a batch list and a side-by-side text comparison" width="100%"></a></p>

Operation history shows the outcome for each item and lets you undo supported replacements. Tabs saved when you exit stay out of the list of manual closures.

## Collection and remote transfers

**Collection**

Drag in files from several folders or add the current selection. Go to the destination, select all and copy or move the group. Double-click an item to open it. Removing it from Collection leaves the original in place.

<a href="docs/screenshots/en-US/collection.png"><img src="docs/screenshots/en-US/collection.png" alt="Three files from Projects and Library in the collection" width="100%"></a>

**Remote Drawer**

Open a remote pane from Home or a folder. Browse a connected device, WebDAV or SFTP alongside local files. In a narrow pane, type, size and date move below the filename.

Paste a remote file path into the remote address bar and press Enter to download it to the current local folder. Folder paths still open folders.

<a href="docs/screenshots/en-US/remote-drawer.png"><img src="docs/screenshots/en-US/remote-drawer.png" alt="Local files next to a WebDAV folder with the remote address menu open" width="100%"></a>

- **Drop targets.** Drop on a highlighted folder to put files inside it. Drop on empty space to use the current directory.
- **Connect a device or server.** Click **+** in the Transfer Hub to add a fixed IP address, WebDAV server or SFTP server. Browse and transfer files in the remote pane. Uploads keep the folder structure. If a file already exists, the new copy gets a number, such as `Report (2).pdf`, so you keep both.
- **Remote paths.** Right-click the address bar to copy or edit a path, or choose **Paste and go**. Narrow panes shorten the middle of long paths on screen. Copy still gives you the full path.

## Menus, bookmarks, and tags

Windows extensions show their own icons in the context menu. If an extension has no icon, FilesMate uses its default menu icon.

<a href="docs/screenshots/en-US/menu-details.png"><img src="docs/screenshots/en-US/menu-details.png" alt="Sidebar shortcuts, file context menu, thumbnail options and system tray menu" width="100%"></a>

**Context menu editor**

Reorder commands, hide items and group actions in submenus. Open the full Windows context menu for extension commands.

<a href="docs/screenshots/en-US/context-menu-editor.png"><img src="docs/screenshots/en-US/context-menu-editor.png" alt="The context menu editor with commands and submenus" width="100%"></a>

**Toolbar layout**

Reorder groups and individual buttons. Preview changes to button labels as you type and keep your preferred commands within reach.

<a href="docs/screenshots/en-US/toolbar-layout.png"><img src="docs/screenshots/en-US/toolbar-layout.png" alt="Toolbar layout" width="100%"></a>

**Bookmarks and history**

Nest bookmark folders and put frequent locations on the bookmark bar. Drag to select a group in bookmarks or access history, or press <kbd>Alt+A</kbd> to select the filtered list.

<a href="docs/screenshots/en-US/bookmarks.png"><img src="docs/screenshots/en-US/bookmarks.png" alt="Bookmark settings with left-aligned groups and nested folders" width="100%"></a>

**Tags and icons**

Organize file tags by category and color. Assign a Kubai line icon to each category to distinguish projects in the sidebar.

<a href="docs/screenshots/en-US/tag-icons.png"><img src="docs/screenshots/en-US/tag-icons.png" alt="Tags and icons" width="100%"></a>

<a id="ai-clients"></a>

## MCP connections

FilesMate has no built-in AI. It provides local file tools through MCP. No external AI client is configured unless you choose one.

In **Settings → MCP connections**, select a client and choose **Connect selected**. Restart the client and follow its permission prompts. Make requests in that client. The client and model decide when to call a tool.

Some clients start a background process (`filesmate-rust.exe --mcp`) when a session opens so they can list the tools. Listing the tools does not scan your drives. The first tool call or resource read triggers the installed app’s integrity check. The connection reuses that result and waits quietly between requests. Setup disconnects this copy’s MCP sessions during upgrades. If your client stays disconnected afterward, reconnect it or restart the client.

**Skill updates.** On the first launch after an in-place upgrade, FilesMate updates its unmodified Skill for clients still connected to this installation. It keeps the original language and leaves custom or disconnected setups alone. Restart the client to load the new guide.

- **Find and inspect.** Try “Find the final exams in Documents” or “Which downloads have identical contents?” Search names and text, browse a directory tree, check disk usage, compare SHA-256 hashes and inspect file locks.
- **Combined search.** Try “Find history exams in Downloads and Documents, exclude mock exams and count matches by folder.” Name queries prefer the existing index. Use `use_index:false` to check unindexed paths. Compact trees keep names and byte counts and flag partial samples.
- **Document text.** Narrow the scope first. Search UTF-8 text, DOCX, XLSX, PPTX, PDF text and bookmarks. Matches include snippets and PDF page numbers when available. Local Windows OCR is optional for scans. Check skipped files for extraction gaps.
- **Disk usage.** Get cleanup candidates with a single scan. Search and space snapshots last 30, 60 or 120 seconds by size. Check estimated memory and lifetime, then call `release_snapshot` when finished. Low memory can evict snapshots earlier.
- **Use the desktop.** With window integration enabled, ask about open tabs, reveal a file or preview it. You can also look up tags, the Collection and the Recycle Bin.
- **Search by tag.** Try “Find files tagged Revision.” `tags_manage` supports paginated results. Local copy and move previews cannot send files to remote devices.
- **Client permissions**　In **Settings → MCP connections → Permissions**, choose **Read-only** or **Read and write** for each client. You can allow folder creation, copying, moving and renaming separately. Without a folder limit, these rules apply across local drives the client can access. With a limit, both source and destination must be inside the selected folder for automatic operations. Overwriting and restoring always require confirmation.
- **Review requests**　FilesMate groups pending requests in one resizable window. You can review individual items while the client stays connected. Ask for a status update with the original job ID to avoid submitting a task twice.
- **Recycle with confirmation**　Deletion starts off. Ask the client to preview a cleanup first. Enable **Allow Recycle Bin requests** for that client to proceed. Check the paths in FilesMate and uncheck anything to keep. Each request needs your confirmation, even with automatic file operations enabled. Check operation history for results and available undo actions. Manual `--read-only` connections cannot make changes. Use `--allowed-root` to limit the scope of file tools.

**Detected client types**　Codex · Claude Code · Cursor · Gemini CLI · Antigravity · OpenCode · WorkBuddy · GitHub Copilot · Kivio · DeepSeek Harness

Quit Kivio before connecting. Restart it afterward and enable tools in Kivio if needed. Connecting DeepSeek Harness applies to all profiles for the current user.

[![External clients and permissions](docs/screenshots/en-US/ai-clients.png)](docs/screenshots/en-US/ai-clients.png)

<a id="git-workspace"></a>

## Git Workspace

Install Git and turn on **Enable Git integration** in **Settings → General**. It is off by default. Use it in trusted repositories only. Click the branch next to the address bar to see staged and unstaged files alongside a line-by-line diff. Use the buttons below the diff to move to the previous or next changed file.

Stage or unstage individual files, write a message and confirm the commit. View history, create a local branch or switch branches. A configured upstream enables fast-forward pulls and pushes.

[![Staged changes and a line-by-line diff in Git Workspace](docs/screenshots/en-US/git-workspace.png)](docs/screenshots/en-US/git-workspace.png)

## Settings and migration

Choose where to search on first launch. Indexing continues in the background. Reopen **Settings → General → Quick setup** for an illustrated guide to disk usage, MCP connections and Git.

<details>
<summary>Quick setup · Explore FilesMate</summary>

<a href="docs/screenshots/en-US/quick-setup.png"><img src="docs/screenshots/en-US/quick-setup.png" alt="Quick setup" width="100%"></a>

</details>

**General settings and search**

Choose where to start, restore a session or change what appears on Home. Settings search shows each match with its category. Select a result to jump straight to the control.

<a href="docs/screenshots/en-US/settings-general.png"><img src="docs/screenshots/en-US/settings-general.png" alt="General settings with aligned startup choices and Home switches" width="100%"></a>

**Export and import a profile**

Open **Settings → Diagnostics & recovery → Import and export settings** to export your profile. Restore preferences, bookmarks, file tags, pane layouts, skins and history on another PC.

<a href="docs/screenshots/en-US/diagnostics-backup.png"><img src="docs/screenshots/en-US/diagnostics-backup.png" alt="Export and import a profile" width="100%"></a>

**System file dialog helper.** Use FilesMate for Open, Save As and folder selection in supported apps. The helper carries over the starting location and file type filters. You can switch back to the Windows dialog.

**Backup before import.** FilesMate saves a copy of the current profile first. Sign-in credentials, device pairings and Windows permissions stay on each PC.

## Download and build

FilesMate runs on **Windows 11 x64**.

- **Installer** · Run the Windows x64 `.exe` attached to the release.
- **Portable** · Extract `*-Portable-x64.zip` to a writable folder and open `filesmate-rust.exe`. Settings and the search index stay in the adjacent `FilesMateData` folder.

FilesMate is written in Rust and uses GPUI for GPU-accelerated rendering.

[Download the latest release](https://github.com/DieDust/FilesMate/releases/latest) · [Build from source](docs/build.md) · [Release notes](release-notes/0.1.0-test-beta.20261225.polish440.md#english)

## Credits

The tag picker includes 1,285 Kubai line icons. Their individual SVG sources and MIT license are included in the repository.

[Tag icon sources and license](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md) · [Contributing](CONTRIBUTING.md) · [Report an issue](https://github.com/DieDust/FilesMate/issues)
