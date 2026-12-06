# FilesMate

[English](README.md) · [简体中文](README.zh-CN.md) · **繁體中文** · [日本語](README.ja.md)

FilesMate 是適用於 Windows 11 x64 的開放原始碼檔案管理員，提供 Windows 檔案總管的另一種選擇。程式以 Rust 開發，透過 GPUI 提供 GPU 加速介面。

## 分割窗格與資料夾分頁

在 **設定 → 一般 → 視窗與分頁** 開啟 **進階分頁**，每個分割窗格就有獨立的資料夾分頁。固定的資料夾分頁排在窗格最前面，重新開啟窗格時會回到原本的位置。從固定分頁開啟其他資料夾時，會另開分頁。

<a href="docs/screenshots/zh-TW/advanced-tabs.png"><img src="docs/screenshots/zh-TW/advanced-tabs.png" alt="左右窗格各有獨立的資料夾分頁列，固定分頁排在前方" width="702"></a>

在窗格分頁列的空白處點兩下，即可複製目前的資料夾分頁。按住 <kbd>Ctrl</kbd>，以平常的點擊方式開啟資料夾，就能另開分頁。一般分頁可拖曳到另一個視窗。

## 全域搜尋與啟動器

可以搜尋檔案名稱、文件內文，或同時搜尋兩者。全域搜尋會醒目標示支援文件中相符的段落。檔案管理員和啟動器共用本機的 NTFS 檔名索引與內文索引，更換關鍵字或重新啟動後也能沿用已建立索引的內文。

<a href="docs/screenshots/zh-TW/global-search.png"><img src="docs/screenshots/zh-TW/global-search.png" alt="全域搜尋同時顯示相符檔名與醒目標示的文件內文片段" width="702"></a>

按 <kbd>Alt+Space</kbd> 開啟啟動器，即可搜尋檔案、文件內文和已安裝的應用程式。按 <kbd>Enter</kbd> 開啟首筆或選取的結果。若檔案格式受支援，按 <kbd>Space</kbd> 可預覽首筆或選取的檔案。

<a href="docs/screenshots/zh-TW/launcher-search.png"><img src="docs/screenshots/zh-TW/launcher-search.png" alt="啟動器的搜尋結果與空白鍵預覽提示" width="480"></a>

## 選單、書籤與設定

| 右鍵選單編輯 | 分頁列右鍵選單 |
| :--- | :--- |
| <a href="docs/screenshots/zh-TW/context-menu-editor.png"><img src="docs/screenshots/zh-TW/context-menu-editor.png" alt="顯示指令與子選單的右鍵選單編輯器" width="340"></a> | <a href="docs/screenshots/zh-TW/tab-context-menu.png"><img src="docs/screenshots/zh-TW/tab-context-menu.png" alt="頂端分頁列右鍵選單中的分頁與視窗指令" width="340"></a> |
| 調整指令順序與顯示方式，並編排子選單。 | 在分頁上按右鍵即可固定。加號右側也能開啟選單，分頁與視窗指令分組顯示，可一次關閉閒置至少五分鐘的未固定分頁。 |
| **書籤** | **一般設定與搜尋** |
| <a href="docs/screenshots/zh-TW/bookmarks.png"><img src="docs/screenshots/zh-TW/bookmarks.png" alt="書籤設定中靠左對齊的群組與巢狀資料夾" width="340"></a> | <a href="docs/screenshots/zh-TW/settings-general.png"><img src="docs/screenshots/zh-TW/settings-general.png" alt="一般設定中對齊的啟動選項與首頁開關" width="340"></a> |
| 用多層資料夾整理書籤，把常用位置加到書籤列。管理書籤和瀏覽歷程時，可拖曳框選，或按 <kbd>Alt+A</kbd> 全選篩選後的項目。 | 啟動選項與首頁開關採用一致的對齊方式。設定搜尋會顯示項目所屬類別，選取結果即可跳到對應的控制項。 |

- 重新排列工具列群組，並即時預覽按鈕名稱的變更。[工具列配置](docs/screenshots/zh-TW/toolbar-layout.png)
- 依種類整理標籤，並為各類選擇 Kubai 線條圖示。[標籤與圖示](docs/screenshots/zh-TW/tag-icons.png)
- 按 <kbd>Ctrl+L</kbd> 編輯完整路徑，或貼上要前往的位址。[位址列](docs/screenshots/zh-TW/address-bar.png)

## 內建佈景主題

| 霧藍 · 淺色 | 暖紙 · 淺色 |
| :--- | :--- |
| <a href="docs/screenshots/zh-TW/skin-mist-blue-light.png"><img src="docs/screenshots/zh-TW/skin-mist-blue-light.png" alt="套用霧藍淺色佈景主題的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-TW/skin-warm-paper-light.png"><img src="docs/screenshots/zh-TW/skin-warm-paper-light.png" alt="套用暖紙淺色佈景主題的 FilesMate" width="340"></a> |
| **霧藍 · 深色** | **暖紙 · 深色** |
| <a href="docs/screenshots/zh-TW/skin-mist-blue-dark.png"><img src="docs/screenshots/zh-TW/skin-mist-blue-dark.png" alt="套用霧藍深色佈景主題的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-TW/skin-warm-paper-dark.png"><img src="docs/screenshots/zh-TW/skin-warm-paper-dark.png" alt="套用暖紙深色佈景主題的 FilesMate" width="340"></a> |

……更多佈景主題與自訂配色可在 **設定 → 外觀** 中選用。

## 檔案工具

| 快速預覽 | 批次重新命名 |
| :--- | :--- |
| <a href="docs/screenshots/zh-TW/quick-preview.png"><img src="docs/screenshots/zh-TW/quick-preview.png" alt="快速預覽中顯示文件大綱與 Markdown 內容" width="340"></a> | <a href="docs/screenshots/zh-TW/batch-rename.png"><img src="docs/screenshots/zh-TW/batch-rename.png" alt="批次重新命名中顯示原始檔名與加上編號後的名稱" width="340"></a> |
| 按 **空白鍵** 預覽支援的文件、圖片和音訊。 | 先預覽編號與命名規則的效果，再套用到選取的檔案。 |
| **誰在佔用** | **資料夾樹狀檢視** |
| <a href="docs/screenshots/zh-TW/lock-owners.png"><img src="docs/screenshots/zh-TW/lock-owners.png" alt="展開佔用處理程序後顯示的檔案路徑" width="340"></a> | <a href="docs/screenshots/zh-TW/tree-view.png"><img src="docs/screenshots/zh-TW/tree-view.png" alt="帶有連續階層導引線的多層資料夾" width="340"></a> |
| 查看哪些處理程序正在使用檔案或資料夾，並要求解除佔用。 | 直接在清單中展開資料夾，可在設定中選擇是否顯示階層導引線。 |

批次操作時可逐項查看同名衝突，並排比對新舊版本。操作記錄會保留每一項的結果，符合條件的取代可在這裡復原。

<a href="docs/screenshots/zh-TW/file-conflicts.png"><img src="docs/screenshots/zh-TW/file-conflicts.png" alt="同名項目清單和文字新舊版本的並排比較" width="600"></a>

## 下載與建置

適用於 **Windows 11 x64**。

- **安裝版** · 執行發行頁面中的 Windows x64 `.exe` 安裝程式。
- **可攜版** · 將 `*-Portable-x64.zip` 解壓縮到可寫入的資料夾，再開啟 `filesmate-rust.exe`。設定與搜尋索引會儲存在同一位置的 `FilesMateData` 資料夾。

[下載最新版](https://github.com/DieDust/FilesMate/releases/latest) · [從原始碼建置（英文）](docs/build.md) · [版本說明](release-notes/0.1.0-test-beta.20261206.polish314.md#繁體中文)

## 致謝

標籤圖示選擇器收錄 1,285 個 Kubai 線條圖示。儲存庫包含各圖示的 SVG 原始檔及 MIT 授權條款。

[圖示原始檔與授權（英文）](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [第三方授權聲明（英文）](THIRD-PARTY-NOTICES.md) · [參與貢獻（英文）](CONTRIBUTING.md) · [回報問題](https://github.com/DieDust/FilesMate/issues)
