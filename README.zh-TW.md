# FilesMate

[English](README.md) · [简体中文](README.zh-CN.md) · **繁體中文** · [日本語](README.ja.md)

FilesMate 是適用於 Windows 11 x64 的開放原始碼檔案管理員，提供 Windows 檔案總管的另一種選擇。程式以 Rust 開發，透過 GPUI 提供 GPU 加速介面。支援分頁、分割窗格、資料夾樹狀檢視、NTFS 檔名索引、文件內文搜尋、快速預覽及批次重新命名。

## 內建佈景主題

| 霧藍 · 淺色 | 暖紙 · 淺色 |
| :--- | :--- |
| <a href="docs/screenshots/zh-TW/skin-mist-blue-light.png"><img src="docs/screenshots/zh-TW/skin-mist-blue-light.png" alt="套用霧藍淺色佈景主題的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-TW/skin-warm-paper-light.png"><img src="docs/screenshots/zh-TW/skin-warm-paper-light.png" alt="套用暖紙淺色佈景主題的 FilesMate" width="340"></a> |
| **霧藍 · 深色** | **暖紙 · 深色** |
| <a href="docs/screenshots/zh-TW/skin-mist-blue-dark.png"><img src="docs/screenshots/zh-TW/skin-mist-blue-dark.png" alt="套用霧藍深色佈景主題的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-TW/skin-warm-paper-dark.png"><img src="docs/screenshots/zh-TW/skin-warm-paper-dark.png" alt="套用暖紙深色佈景主題的 FilesMate" width="340"></a> |

……更多佈景主題與自訂配色可在 **設定 → 外觀** 中選用。

## 瀏覽與搜尋

<table>
<tr><th colspan="2" align="left">分頁與分割窗格</th></tr>
<tr><td colspan="2"><a href="docs/screenshots/zh-TW/split-panes.png"><img src="docs/screenshots/zh-TW/split-panes-wide.png" alt="同一個視窗並排顯示兩個資料夾" width="702"></a></td></tr>
<tr><td colspan="2">並排瀏覽兩個資料夾，也可以將分頁拖曳到另一個視窗。</td></tr>
<tr><th width="340" align="left">可編輯的位址列</th><th width="340" align="left">全域搜尋</th></tr>
<tr><td width="340"><a href="docs/screenshots/zh-TW/address-bar.png"><img src="docs/screenshots/zh-TW/address-bar.png" alt="選取完整路徑以便編輯的位址列" width="340"></a></td><td width="340"><a href="docs/screenshots/zh-TW/global-search.png"><img src="docs/screenshots/zh-TW/global-search.png" alt="全域搜尋視窗顯示相符的檔名" width="340"></a></td></tr>
<tr><td width="340">按 <kbd>Ctrl+L</kbd> 編輯完整路徑，或貼上要前往的位址。</td><td width="340">按 <kbd>Alt+Space</kbd> 搜尋已建立索引的檔名，也能在完整搜尋頁搜尋文件內文。</td></tr>
</table>

## 自訂工作區

| 右鍵選單編輯 | 自訂工具列 |
| :--- | :--- |
| <a href="docs/screenshots/zh-TW/context-menu-editor.png"><img src="docs/screenshots/zh-TW/context-menu-editor.png" alt="顯示指令與子選單的右鍵選單編輯器" width="340"></a> | <a href="docs/screenshots/zh-TW/toolbar-layout.png"><img src="docs/screenshots/zh-TW/toolbar-layout.png" alt="顯示即時預覽與指令群組的工具列編輯器" width="340"></a> |
| 調整指令順序與顯示方式，並編排子選單。 | 重新排列工具列群組，並即時預覽按鈕名稱的變更。 |
| **書籤** | **標籤與圖示** |
| <a href="docs/screenshots/zh-TW/bookmarks.png"><img src="docs/screenshots/zh-TW/bookmarks.png" alt="設定中顯示的資料夾書籤群組" width="340"></a> | <a href="docs/screenshots/zh-TW/tag-icons.png"><img src="docs/screenshots/zh-TW/tag-icons.png" alt="顯示 Kubai 圖示的標籤圖示選擇器" width="340"></a> |
| 將常用資料夾分組，再把需要的位置加入書籤列。 | 依種類整理標籤，並為各種類選擇 Kubai 線條圖示。 |

## 檔案工具

| 快速預覽 | 批次重新命名 |
| :--- | :--- |
| <a href="docs/screenshots/zh-TW/quick-preview.png"><img src="docs/screenshots/zh-TW/quick-preview.png" alt="快速預覽中顯示文件大綱與 Markdown 內容" width="340"></a> | <a href="docs/screenshots/zh-TW/batch-rename.png"><img src="docs/screenshots/zh-TW/batch-rename.png" alt="批次重新命名中顯示原始檔名與加上編號後的名稱" width="340"></a> |
| 按 **空白鍵** 預覽支援的文件、圖片和音訊。 | 先預覽編號與命名規則的效果，再套用到選取的檔案。 |
| **誰在佔用** | **資料夾樹狀檢視** |
| <a href="docs/screenshots/zh-TW/lock-owners.png"><img src="docs/screenshots/zh-TW/lock-owners.png" alt="展開佔用處理程序後顯示的檔案路徑" width="340"></a> | <a href="docs/screenshots/zh-TW/tree-view.png"><img src="docs/screenshots/zh-TW/tree-view.png" alt="帶有連續階層導引線的多層資料夾" width="340"></a> |
| 查看哪些處理程序正在使用檔案或資料夾，並要求解除佔用。 | 直接在清單中展開資料夾，可在設定中選擇是否顯示階層導引線。 |

## 下載與建置

適用於 **Windows 11 x64**。

- **安裝版** · 執行發行頁面中的 Windows x64 `.exe` 安裝程式。
- **可攜版** · 將 `*-Portable-x64.zip` 解壓縮到可寫入的資料夾，再開啟 `filesmate-rust.exe`。設定與搜尋索引會儲存在同一位置的 `FilesMateData` 資料夾。

[下載最新版](https://github.com/DieDust/FilesMate/releases/latest) · [從原始碼建置（英文）](docs/build.md) · [版本說明（英文與簡體中文）](release-notes/0.1.0-test-beta.20261203.polish279.md)

## 致謝

標籤圖示選擇器收錄 1,285 個 Kubai 線條圖示。儲存庫包含各圖示的 SVG 原始檔及 MIT 授權條款。

[圖示原始檔與授權（英文）](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [第三方授權聲明（英文）](THIRD-PARTY-NOTICES.md) · [參與貢獻（英文）](CONTRIBUTING.md) · [回報問題](https://github.com/DieDust/FilesMate/issues)
