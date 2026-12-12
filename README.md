<h1 align="center"><img src="crates/desktop/assets/brand.png" width="34" alt=""> FilesMate</h1>

<p align="center"><strong>English</strong> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a></p>

<p align="center">An open-source file manager for Windows 11 x64 with split panes, full-text search and remote transfers.</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Rust-Polish390-Upgrade-x64.exe">Windows installer</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Polish390-Portable-x64.zip">Portable ZIP</a> ·
  <a href="release-notes/0.1.0-test-beta.20261212.polish390.md#english">Release notes</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">All releases</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/en-US/advanced-tabs-dark.png">
  <img src="docs/screenshots/en-US/advanced-tabs.png" width="100%" alt="Projects and Library side by side, each with its own pinned folder tab">
</picture>

## Work in two folders at once

Turn on **Advanced tabs** in **Settings → General → Windows and tabs**. Switch projects on the left while keeping reference files open on the right. Rename the top tab and each pane’s tabs independently. Your names return when you restore the session.

| Collection | Remote Drawer |
| --- | --- |
| <a href="docs/screenshots/en-US/collection.png"><img src="docs/screenshots/en-US/collection.png" width="440" alt="Collection in dark mode with files from Projects and Library"></a> | <a href="docs/screenshots/en-US/remote-drawer.png"><img src="docs/screenshots/en-US/remote-drawer.png" width="440" alt="Local files next to a WebDAV folder with the remote address menu open"></a> |
| Gather files from different folders, then copy or move them together. Removing an item from Collection leaves the original in place. | Drag files between your PC and a remote folder. Right-click the remote address bar to copy or edit a path, or choose **Paste and go**. |

## Everyday tasks

- **Find and preview** Press <kbd>Alt</kbd> + <kbd>Space</kbd> to search filenames, document text and apps. Select a supported file and press <kbd>Space</kbd> to preview it.
- **Switch and reopen tabs** Use <kbd>Ctrl</kbd> + <kbd>1</kbd> through <kbd>8</kbd> for the first eight tabs and <kbd>Ctrl</kbd> + <kbd>9</kbd> for the last. Reopen a tab from **Home → Recently closed**.
- **Review changes** Preview batch renames, compare same-name files side by side and undo supported operations from the history.
- **Move to another PC** Export your profile from **Settings → Files and folders → Backup and safety**. Restore bookmarks, tags, tabs, themes and history on the new PC. FilesMate backs up the current profile before importing.

---

For portable use, extract the ZIP to a writable folder and run <code>filesmate-rust.exe</code>. Settings and search indexes stay in <code>FilesMateData</code> beside the app.

[Build from source (Rust / GPUI)](docs/build.md) · [Contribute](CONTRIBUTING.md) · [Report an issue](https://github.com/DieDust/FilesMate/issues) · [Apache-2.0](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md) · [Kubai icon license](crates/desktop/assets/kubai-tag-icons/README.md)
