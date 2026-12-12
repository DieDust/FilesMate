<h1 align="center"><img src="crates/desktop/assets/brand.png" width="34" alt=""> FilesMate</h1>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <strong>繁體中文</strong> · <a href="README.ja.md">日本語</a></p>

<p align="center">適用於 Windows 11 x64 的開源檔案管理員，支援獨立分欄、全文搜尋和遠端傳輸。</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Rust-Polish390-Upgrade-x64.exe">下載安裝版</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Polish390-Portable-x64.zip">可攜版 ZIP</a> ·
  <a href="release-notes/0.1.0-test-beta.20261212.polish390.md#繁體中文">更新紀錄</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">所有版本</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/zh-TW/advanced-tabs-dark.png">
  <img src="docs/screenshots/zh-TW/advanced-tabs.png" width="100%" alt="專案和資料庫並排顯示，各欄都有獨立的資料夾分頁">
</picture>

## 並排整理檔案

在 **設定 → 一般 → 視窗與分頁** 開啟**進階分頁**。在左欄切換專案時，右欄可以一直顯示參考資料。頂端分頁和欄內分頁可以分別重新命名，下次還原時會保留名稱。

<table>
<tr>
<td width="50%" valign="top">

**收納**

<a href="docs/screenshots/zh-TW/collection.png"><img src="docs/screenshots/zh-TW/collection.png" width="100%" alt="深色模式下的收納列，顯示來自專案和資料庫的三個檔案"></a>

將不同資料夾的檔案加入收納，再一起複製或移動。從收納移除時會保留原始檔案。

</td>
<td width="50%" valign="top">

**遠端檔案抽屜**

<a href="docs/screenshots/zh-TW/remote-drawer.png"><img src="docs/screenshots/zh-TW/remote-drawer.png" width="100%" alt="本機專案與 WebDAV 資料夾並排顯示，遠端位址列已開啟右鍵選單"></a>

在本機與遠端之間拖放檔案。在遠端位址列按右鍵，即可複製路徑、編輯路徑或貼上並前往。

</td>
</tr>
</table>

## 常用操作

- **搜尋與預覽**　按 <kbd>Alt</kbd> + <kbd>Space</kbd> 尋找檔案、文件內文或應用程式。選取檔案後按 <kbd>Space</kbd> 即可預覽支援的格式。
- **切換與還原分頁**　用 <kbd>Ctrl</kbd> + <kbd>1</kbd> 到 <kbd>8</kbd> 切換頂端分頁，<kbd>Ctrl</kbd> + <kbd>9</kbd> 跳到最後一個。從 **首頁 → 最近關閉** 重新開啟誤關的分頁。
- **核對檔案變更**　批次重新命名前可預覽新名稱，遇到同名檔案時可並排比較內容。支援復原的操作可從操作記錄還原。
- **移轉設定**　在 **設定 → 檔案與資料夾 → 備份與安全** 匯出設定，換電腦後可還原書籤、標籤、分頁、外觀與歷史記錄。匯入前會自動備份目前的設定。

---

使用可攜版時，請解壓縮至可寫入的資料夾，再執行 <code>filesmate-rust.exe</code>。設定與索引會存放在同一位置的 <code>FilesMateData</code> 資料夾。

[從原始碼建置 (Rust / GPUI)](docs/build.md) · [參與貢獻](CONTRIBUTING.md) · [回報問題](https://github.com/DieDust/FilesMate/issues) · [Apache-2.0](LICENSE) · [第三方聲明](THIRD-PARTY-NOTICES.md) · [Kubai 圖示授權](crates/desktop/assets/kubai-tag-icons/README.md)
