# Third-party notices

FilesMate's original code is licensed under [Apache-2.0](LICENSE). Third-party code, assets, and data retain the terms listed below.

## Source components and assets

| Component | Use and license |
| --- | --- |
| GPUI 0.2.2 | Zed's UI framework, adapted for FilesMate. [Upstream GPUI package](https://crates.io/crates/gpui/0.2.2) · [Apache-2.0](vendor/gpui/LICENSE-APACHE) |
| AccessKit Windows 0.35.1 | Windows accessibility adapter, adapted for FilesMate. [Upstream AccessKit package](https://crates.io/crates/accesskit_windows/0.35.1) · [MIT](vendor/accesskit_windows/LICENSE-MIT) or [Apache-2.0](vendor/accesskit_windows/LICENSE-APACHE) |
| Lertaro Core and PluginSdk v5.13.1 | Adapted for the FilesMate indexing companion. [Upstream release](https://github.com/Lertaro/Lertaro/releases/tag/v5.13.1) · [MIT](components/lertaro/static-host/LICENSE.Lertaro.txt) |
| Kubai Icons | 1,285 line icons embedded in the tag picker. Copyright 2026 Kubai087 and the Kubai Icons contributors. [Individual SVG files and pack instructions](crates/desktop/assets/kubai-tag-icons/README.md) · [Upstream icon licensing](https://github.com/kubai087/kubai-icons/blob/v2.1.0/LICENSING.md#the-icons-mit) · [MIT](crates/desktop/assets/kubai-tag-icons/LICENSE) |
| Unicode Character Database 17.0.0 | The Unihan `kMandarin` property provides data for pinyin initial navigation. [Unihan documentation](https://www.unicode.org/reports/tr38/tr38-39.html#kMandarin) · [Unicode-3.0](crates/directory/UNICODE-ALPHABET-LICENSE.txt) |
| SQLite and Rust dependencies | FilesMate uses SQLite through `rusqlite`. [SQLite copyright](https://www.sqlite.org/copyright.html) · [Cargo.lock](Cargo.lock) pins the Rust workspace dependencies. The compiled distribution carries their license texts and references in `licenses/Rust-crate-notices.txt`. |

## Distributed components

Paths below are relative to the FilesMate executable, after installation or extraction.

| Component | Source and notices |
| --- | --- |
| PDFium 157.0.8100.0 | PDF rendering in the preview pane. `pdf-engine/notices/` contains the build provenance and PDFium and dependency licenses. [PDFium license](https://pdfium.googlesource.com/pdfium/+/refs/heads/main/LICENSE) · [Pinned binary release](https://github.com/bblanchon/pdfium-binaries/releases/tag/chromium%2F8100) |
| Microsoft Visual C++ Runtime | `vcruntime140.dll` is the Microsoft runtime used by the bundled native components. [Microsoft redistributable documentation](https://learn.microsoft.com/en-us/cpp/windows/determining-which-dlls-to-redistribute) |
| NSIS 3.13 | The installer uses NSIS with LZMA compression. [NSIS license and notices](installer/NSIS-COPYING.txt) · [NSIS source release](https://sourceforge.net/projects/nsis/files/NSIS%203/3.13/) |
