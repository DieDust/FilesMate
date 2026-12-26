<h1 align="center"><img src="crates/desktop/assets/brand-c.svg" width="34" alt=""> FilesMate</h1>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <strong>繁體中文</strong> · <a href="README.ja.md">日本語</a></p>

<p align="center">以 Rust 開發的 Windows 11 x64 開放原始碼檔案管理員</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261226.polish446/FilesMate-Rust-Polish446-Upgrade-x64.exe">安裝版</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261226.polish446/FilesMate-Polish446-Portable-x64.zip">可攜版</a> ·
  <a href="release-notes/0.1.0-test-beta.20261226.polish446.md#繁體中文">更新紀錄</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">所有版本</a> ·
  <a href="#下載與建置">建置指南</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/zh-TW/advanced-tabs-dark.png">
  <img src="docs/screenshots/zh-TW/advanced-tabs.png" width="100%" alt="霧藍佈景主題下，左右窗格分別釘選專案與資料庫，側邊欄列出 WebDAV 和 SFTP 伺服器">
</picture>

<table align="center">
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#分割窗格與資料夾分頁">分割窗格</a></strong><br>兩到四個窗格可獨立切換資料夾</td>
    <td width="33%" align="center" valign="top"><strong><a href="#全域搜尋與啟動器">全域搜尋</a></strong><br>Alt+空白鍵找檔案、內文和程式</td>
    <td width="33%" align="center" valign="top"><strong><a href="#檔案工具">檔案工具</a></strong><br>空白鍵預覽、批次改名、查佔用</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#檔案傳輸">跨裝置快傳</a></strong><br>區網互傳，手機掃碼收發</td>
    <td width="33%" align="center" valign="top"><strong><a href="#收納與遠端傳輸">收納與遠端</a></strong><br>收納檔案、WebDAV 與 SFTP</td>
    <td width="33%" align="center" valign="top"><strong><a href="#同名檔案比對與復原">比對與復原</a></strong><br>比對同名檔案，還原舊版</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#選單書籤與標籤">選單與書籤</a></strong><br>自訂工具列和檔案標籤</td>
    <td width="33%" align="center" valign="top"><strong><a href="#內建佈景主題">佈景主題</a></strong><br>六款主題，支援深淺色</td>
    <td width="33%" align="center" valign="top"><strong><a href="#設定與移轉">設定移轉</a></strong><br>換電腦時還原書籤和工作階段</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#space-analysis">磁碟空間分析</a></strong><br>依資料夾、類型與大型檔案檢視用量</td>
    <td width="33%" align="center" valign="top"><strong><a href="#ai-clients">MCP 連接</a></strong><br>讓外部用戶端呼叫本機檔案工具</td>
    <td width="33%" align="center" valign="top"><strong><a href="#git-workspace">Git 工作台</a></strong><br>檢視差異、暫存、提交與切換分支</td>
  </tr>
</table>

## 分割窗格與資料夾分頁

在左欄切換專案，右欄仍可顯示參考資料。在 **設定 → 一般 → 視窗與分頁** 開啟 **進階分頁**，分成兩到四個窗格時，每個窗格都有自己的資料夾分頁。頂端分頁與窗格內的分頁可以分別重新命名，還原上次工作階段時會保留名稱。

- **釘選與開啟**　釘選的資料夾會排在各欄最前面，重新展開窗格時會回到原位。從釘選的分頁開啟其他資料夾會另開分頁。按住 <kbd>Ctrl</kbd> 開啟資料夾也能另開分頁。
- **複製與移動**　在窗格分頁列的空白處按兩下即可複製目前的分頁。一般分頁可以拖到其他窗格或視窗，拖曳時停留在目標分頁上即可切換。
- **切換與復原**　<kbd>Ctrl+1</kbd> 到 <kbd>Ctrl+8</kbd> 切換頂端分頁，<kbd>Ctrl+9</kbd> 跳到最後一個。首頁可以分別顯示「最近使用」和「最近關閉」，點選已關閉的分頁即可重新開啟。

按一下頂部分頁的資料夾名稱即可切換窗格。各窗格平分標題字數上限，設為 0 時自動調整。 [查看三個窗格的配置](docs/screenshots/zh-TW/split-panes-wide.png)

<a href="docs/screenshots/zh-TW/split-panes.png"><img src="docs/screenshots/zh-TW/split-panes.png" alt="四個窗格共用一個頂部分頁，目前的「研究」窗格以藍色標示" width="100%"></a>

<table>
<tr>
  <th width="50%">分頁列右鍵選單</th>
  <th width="50%">位址列與導覽</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/tab-context-menu.png"><img src="docs/screenshots/zh-TW/tab-context-menu-detail.png" alt="頂端分頁列右鍵選單中的分頁與視窗指令" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/address-bar.png"><img src="docs/screenshots/zh-TW/address-bar-detail.png" alt="位址列與導覽" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

在分頁上按右鍵可釘選、重新命名或還原預設名稱。加號右側的選單將分頁與視窗指令分組顯示，還能一次關閉閒置至少五分鐘的未釘選分頁。

</td>
<td valign="top">

按 <kbd>Ctrl+L</kbd> 編輯完整路徑或貼上要前往的位址。滑鼠側鍵可在目前窗格中前進或後退，還能設定在檔案清單空白處按兩下回到上一層。

將檔案拖到位址列中的上層資料夾，同一磁碟區預設移動，跨磁碟區預設複製。按住 <kbd>Ctrl</kbd> 可複製，按住 <kbd>Shift</kbd> 可移動。剪下後圖示和文字會變淡，按 <kbd>Esc</kbd> 可取消剪下。

</td>
</tr>
</table>

## 全域搜尋與啟動器

只記得文件中的一句話時，可以直接搜尋內文。也可以只搜尋檔名，或同時搜尋兩者。全域搜尋會醒目標示支援格式中相符的段落，方便開啟前先確認內容。

<a href="docs/screenshots/zh-TW/global-search.png"><img src="docs/screenshots/zh-TW/global-search.png" alt="全域搜尋同時顯示相符檔名與醒目標示的文件內文片段" width="100%"></a>

**篩選搜尋結果**　在資料夾或全域搜尋中，開啟「篩選 → 副檔名」並輸入 `png pdf`，再點選需要的格式，可複選。選單會顯示已選項目。按 **×** 只清除關鍵字，按「清除篩選」則會保留關鍵字。

**切換視窗後**　全域檔名搜尋完成後，切換到其他視窗或分頁會暫停自動重新整理結果清單。索引會繼續記錄檔案變更，切回來時再一次更新，不必重新輸入關鍵字。

**本機與 NAS**　檔案管理員與啟動器共用本機的 NTFS 檔名索引與內文索引，變更關鍵字或重新啟動後都能沿用。SMB 共用資料夾與對應的網路磁碟機離線時仍能搜尋已建立索引的檔名，開啟檔案時會核對實際路徑。

**啟動器**　按 <kbd>Alt+Space</kbd> 搜尋檔案、文件內文和已安裝的應用程式。按 <kbd>Enter</kbd> 開啟選取的結果，按 <kbd>Space</kbd> 預覽支援的檔案。未選取時會使用第一筆結果。

<p align="center"><a href="docs/screenshots/zh-TW/launcher-search.png"><img src="docs/screenshots/zh-TW/launcher-search.png" alt="啟動器的搜尋結果與空白鍵預覽提示" width="100%"></a></p>

<table>
<tr>
  <th width="50%">命令面板</th>
  <th width="50%">常用資料夾</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/command-palette.png"><img src="docs/screenshots/zh-TW/command-palette-detail.png" alt="命令面板" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/quick-jump.png"><img src="docs/screenshots/zh-TW/quick-jump-detail.png" alt="常用資料夾" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

按 <kbd>Ctrl+K</kbd> 輸入操作名稱，從目前的資料夾開啟終端機、複製完整路徑、切換窗格或計算檔案雜湊值。

</td>
<td valign="top">

按 <kbd>Ctrl+J</kbd> 尋找常用資料夾。用 `#標籤名稱` 或 `@書籤名稱` 篩選，按 <kbd>Enter</kbd> 前往，或按 <kbd>Ctrl+Enter</kbd> 在新分頁中開啟。

</td>
</tr>
</table>

<a id="space-analysis"></a>

## 磁碟空間分析

在磁碟機或資料夾上按右鍵，選擇 **磁碟空間分析**。色塊越大，占用空間越多。沿著資料夾標題逐層查看，相同副檔名會使用相同顏色。將游標移到色塊上可查看完整路徑。按兩下進入資料夾，也可沿用自訂開啟方式，並用工具列返回上一頁或上一層。

- **找出大型檔案**　依類型檢視空間用量，再切換到大型檔案清單。按 <kbd>Ctrl+F</kbd> 篩選現有結果，無需重新掃描。按一下圖例中的副檔名即可查看對應檔案，按上一頁回到原圖。
- **看懂容量**　拉寬清單即可比較檔案數及資料夾數。若磁碟提供配置大小，還可比較檔案大小與磁碟用量。其餘已用空間包含未列入檔案樹的用量，例如檔案系統中繼資料。
- **邊看邊整理**　把分析分頁拖入分割窗格，與目的地並排使用。新版 NTFS 服務支援以 MFT 分析整顆磁碟，一般資料夾支援平行掃描。按 <kbd>Esc</kbd> 取消。

[![空間分析的階層、大小和類型色塊](docs/screenshots/zh-TW/space-analysis.png)](docs/screenshots/zh-TW/space-analysis.png)

## 檔案傳輸

在 **設定 → 裝置與傳輸** 啟用跨裝置檔案傳輸，再按 **開啟快傳視窗**。將視窗置頂，就能從不同資料夾拖入檔案。

<table>
<tr>
  <th width="50%">區域網路快傳</th>
  <th width="50%">手機掃碼收發</th>
</tr>
<tr>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/zh-TW/quick-transfer.png"><img src="docs/screenshots/zh-TW/quick-transfer.png" alt="快傳視窗已選取 Studio，三份旅遊資料準備傳送，下方列出 FilesMate 與 LocalSend 裝置" width="100%"></a></td>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/zh-TW/qr-transfer.png"><img src="docs/screenshots/zh-TW/qr-transfer.png" alt="掃碼頁面顯示兩份可下載的檔案和手機傳來的集合時間，QR Code 僅供示範" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

選取一部或多部使用 FilesMate 或 LocalSend 的裝置，拖入檔案或資料夾即可傳送。切換到「每次詢問」，就能先核對清單與接收資料夾，再按「立即傳送」。

</td>
<td valign="top">

手機與電腦連上同一個區域網路後，用手機掃描快傳視窗中的 QR Code。免裝 App 即可在瀏覽器上傳照片、下載檔案，或與電腦互傳文字和連結。

</td>
</tr>
</table>

從檔案清單重新發起掃碼分享會取代上一批檔案。要追加檔案，可在掃碼視窗按一下新增或直接拖入。在電腦上加入更多檔案時，手機網頁會自動更新，不必重新掃碼。傳輸卡片會顯示進度，完成後可在 **操作記錄** 查看結果。檔案較多時，可在手機上翻頁、跳到指定頁面，或一次下載包含所有檔案的 ZIP 壓縮檔。

## 內建佈景主題

<table>
<tr>
  <th width="50%">霧藍</th>
  <th width="50%">暖紙</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/advanced-tabs.png"><img src="docs/screenshots/zh-TW/skin-mist-blue-detail.png" alt="FilesMate · 霧藍 · 淺色" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/skin-warm-paper-light.png"><img src="docs/screenshots/zh-TW/skin-warm-paper-detail.png" alt="FilesMate · 暖紙 · 淺色" width="100%"></a></td>
</tr>
<tr>
  <th width="50%">灰色</th>
  <th width="50%">Windows 11</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/skin-gray-light.png"><img src="docs/screenshots/zh-TW/skin-gray-detail.png" alt="FilesMate · 灰色 · 淺色" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/skin-explorer-light.png"><img src="docs/screenshots/zh-TW/skin-explorer-detail.png" alt="FilesMate · Windows 11 · 淺色" width="100%"></a></td>
</tr>
</table>

在 **設定 → 外觀** 切換佈景主題。Windows 11 預設使用系統圖示，可個別更換。 [查看 Windows 11 深色模式](docs/screenshots/zh-TW/skin-explorer-dark.png)

## 檔案工具

**快速預覽**

按 <kbd>Space</kbd> 預覽文件、圖片、音訊或影片。閱讀 Markdown 時可從大綱跳轉，PDF 可用縮圖翻頁。按 <kbd>Alt+P</kbd> 顯示右側預覽窗格。

<a href="docs/screenshots/zh-TW/quick-preview.png"><img src="docs/screenshots/zh-TW/quick-preview.png" alt="快速預覽中顯示文件大綱與 Markdown 內容" width="100%"></a>

**批次重新命名**

先設定編號與命名規則，比對原始檔名和新名稱，確認後再套用至選取的檔案。

<a href="docs/screenshots/zh-TW/batch-rename.png"><img src="docs/screenshots/zh-TW/batch-rename.png" alt="批次重新命名中顯示原始檔名與加上編號後的名稱" width="100%"></a>

<table>
<tr>
  <th width="50%">誰在佔用</th>
  <th width="50%">資料夾樹狀檢視</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/lock-owners.png"><img src="docs/screenshots/zh-TW/lock-owners.png" alt="展開佔用處理程序後顯示的檔案路徑" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-TW/tree-view.png"><img src="docs/screenshots/zh-TW/tree-view.png" alt="帶有連續階層導引線的多層資料夾" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

遇到檔案無法移動或刪除時，查看哪些處理程序正在使用檔案或資料夾。展開清單核對路徑後，可以要求解除佔用。

</td>
<td valign="top">

直接在清單中逐層展開資料夾，保留目前的位置。可在設定中切換各層之間的導引線。

</td>
</tr>
</table>

- **圖片與媒體**　滾動滑鼠滾輪可切換同一資料夾內的圖片，並略過其他檔案。按住 <kbd>Ctrl</kbd> 滾動即可縮放。影音預覽也提供同一資料夾的播放清單。
- **壓縮檔**　在快速預覽中檢視 ZIP 內容，再選擇解壓縮的位置。
- **檔案驗證**　計算 MD5、SHA-1、SHA-256 或 SHA-512，貼上發行者提供的雜湊值進行比對。

### 同名檔案比對與復原

批次複製遇到同名檔案時，可逐項查看衝突，並排比對新舊文字，再決定略過、取代或保留兩份。在同一資料夾複製時，會自動產生加上編號的副本。

<p align="center"><a href="docs/screenshots/zh-TW/file-conflicts.png"><img src="docs/screenshots/zh-TW/file-conflicts.png" alt="同名項目清單和文字新舊版本的並排比較" width="100%"></a></p>

操作記錄會保留各項結果，支援復原的取代操作可以在這裡還原。關閉視窗時，為下次工作階段保留的分頁不會列為手動關閉。

## 收納與遠端傳輸

**收納**

將不同資料夾的檔案拖入收納列，或直接加入選取的項目。切換到目的地後可全選，一起複製或移動。按兩下開啟項目，移出收納時會保留原始檔案。

<a href="docs/screenshots/zh-TW/collection.png"><img src="docs/screenshots/zh-TW/collection.png" alt="收納列中來自專案與資料庫的三個檔案" width="100%"></a>

**遠端檔案抽屜**

從首頁或資料夾開啟遠端窗格，並排瀏覽本機和已連線的裝置、WebDAV 或 SFTP 目錄。縮窄窗格時，類型、大小和日期會移到檔名下方。

在遠端位址列貼上遠端檔案的完整路徑，按 Enter 即可下載到本機目前的資料夾。貼上資料夾路徑則會開啟該資料夾。

<a href="docs/screenshots/zh-TW/remote-drawer.png"><img src="docs/screenshots/zh-TW/remote-drawer.png" alt="本機專案與 WebDAV 資料夾並排顯示，遠端位址列已開啟右鍵選單" width="100%"></a>

- **拖放位置**　拖到醒目提示的資料夾時，檔案會存入該資料夾。拖到清單的空白處則存入目前的資料夾。
- **連線至裝置和伺服器**　在快傳視窗按 **＋** 新增固定 IP、WebDAV 或 SFTP 伺服器。連線後可在遠端窗格瀏覽及傳輸檔案。上傳資料夾時會保留子資料夾。目的地已有同名檔案時，新檔名會自動加上編號，例如 `報告 (2).pdf`，原檔會保留。
- **遠端路徑**　在遠端位址列按右鍵，可複製、編輯路徑，或選擇「貼上並前往」。窄欄會省略長路徑的中段，複製時仍會取得完整路徑。

## 選單、書籤與標籤

右鍵選單會優先顯示 Windows 擴充功能提供的圖示。若擴充功能未提供圖示，則使用 FilesMate 的預設選單圖示。

<a href="docs/screenshots/zh-TW/menu-details.png"><img src="docs/screenshots/zh-TW/menu-details.png" alt="側邊欄捷徑、檔案右鍵選單、縮圖顯示選項與系統匣選單" width="100%"></a>

**右鍵選單編輯**

調整指令順序、顯示方式與子選單，把常用操作排在前面。其他擴充指令可從完整的 Windows 右鍵選單開啟。

<a href="docs/screenshots/zh-TW/context-menu-editor.png"><img src="docs/screenshots/zh-TW/context-menu-editor.png" alt="顯示指令與子選單的右鍵選單編輯器" width="100%"></a>

**工具列配置**

重新排列群組與按鈕，修改按鈕名稱時即時預覽，依習慣安排新增、排序和檢視等指令。

<a href="docs/screenshots/zh-TW/toolbar-layout.png"><img src="docs/screenshots/zh-TW/toolbar-layout.png" alt="工具列配置" width="100%"></a>

**書籤與瀏覽歷程**

用多層資料夾整理書籤，把常用位置加到書籤列。管理書籤和瀏覽歷程時，可拖曳框選，或按 <kbd>Alt+A</kbd> 全選篩選後的項目。

<a href="docs/screenshots/zh-TW/bookmarks.png"><img src="docs/screenshots/zh-TW/bookmarks.png" alt="書籤設定中靠左對齊的群組與巢狀資料夾" width="100%"></a>

**標籤與圖示**

依顏色與類別整理檔案標籤，為各類選擇 Kubai 線條圖示，方便在側欄辨識專案。

<a href="docs/screenshots/zh-TW/tag-icons.png"><img src="docs/screenshots/zh-TW/tag-icons.png" alt="標籤與圖示" width="100%"></a>

<a id="ai-clients"></a>

## MCP 連接

FilesMate 沒有內建 AI，也不會自動新增用戶端設定。需要時，可透過 MCP 將本機檔案工具提供給你選擇的外部 AI 用戶端。

開啟 **設定 → MCP 連接**，勾選用戶端後確認。重新啟動所選用戶端，依提示授權後，在該用戶端提出需求。用戶端與模型決定何時呼叫工具。

有些用戶端會在工作階段開始時啟動背景處理程序 `filesmate-rust.exe --mcp`，以取得工具清單。列出工具不會掃描磁碟。首次呼叫工具或讀取資源時才驗證已安裝的主程式。同一連線會沿用驗證結果，閒置時只會等候要求。升級時，安裝程式會中斷此版本的 MCP 連線。如果用戶端沒有自動重新連線，可以手動重新連線或重新啟動用戶端。

**Skill 更新**　原地升級後首次啟動 FilesMate 時，會為仍由這份 FilesMate 管理的用戶端更新未經修改的 Skill，並保留原本的語言。自訂內容與已中斷的連線保持原狀。重新啟動用戶端即可重新載入。

- **搜尋與分析**　試試「在文件中搜尋檔名含有期末考卷的檔案」或「找出下載資料夾中內容相同的檔案」。支援內文搜尋、資料夾樹、空間分析、SHA-256 重複檔案比對與檔案占用檢查。
- **組合搜尋**　試試「在下載與文件中找歷史考古題，排除模擬題，依資料夾列出數量」。依名稱搜尋優先使用現有索引。需要核對未建立索引的檔案時可用 `use_index:false`。目錄樹的 `compact:true` 保留階層與位元組數，並標示不完整的檔案範例。
- **搜尋內文**　先指定資料夾與格式，再檢查 UTF-8 文字、DOCX、XLSX、PPTX、PDF 文字層與書籤。結果附摘要，PDF 有頁碼時會一併顯示。掃描檔可選用 Windows 本機 OCR。無法讀取或超過擷取範圍的檔案會計入略過項目。
- **分析用量**　一次掃描可同時列出清理建議。同一連線中的搜尋與空間快照依大小保留 30、60 或 120 秒，可查看預估用量與剩餘時間。完成工作後可用 `release_snapshot` 主動釋放，記憶體不足時也會提早釋放。
- **視窗連動**　允許視窗連動後，可詢問目前分頁、定位檔案或開啟預覽。也可查詢標籤、收納箱和資源回收筒。
- **依標籤搜尋**　試著問「找出有複習標籤的檔案」。`tags_manage` 支援分頁查詢。預演本機複製及移動時不會將檔案傳送到遠端。
- **用戶端權限**　在「設定 → MCP 連接 → 權限」為各用戶端選擇「唯讀」或「可讀寫」。可分別設定自動建立資料夾、複製、移動及重新命名。未限制資料夾時，設定適用於用戶端可存取的本機磁碟。設定限制後，來源與目的地都在範圍內才能自動執行。覆寫及還原一律需要確認。
- **批次確認**　多筆要求會集中在同一個可調整大小的視窗。只要保持連線，稍後仍能逐項核對。詢問進度時，用戶端可用原任務編號查詢結果，避免重複送出。
- **確認回收**　刪除預設關閉。先請用戶端預覽清理結果，需要時再為該用戶端開啟「允許要求移至資源回收筒」。請在 FilesMate 確認路徑，取消勾選要保留的項目。即使開啟自動操作，每次回收仍需本人確認。結果及可用的復原操作請查看操作記錄。手動設定的 `--read-only` 禁止修改，可用 `--allowed-root` 限制檔案操作範圍。

**可偵測的用戶端**　Codex · Claude Code · Cursor · Gemini CLI · Antigravity · OpenCode · WorkBuddy · GitHub Copilot · Kivio · DeepSeek Harness

請先結束 Kivio。連接後重新啟動 Kivio，視需要在其中啟用工具。 DeepSeek Harness 的連接適用於目前使用者的所有設定檔。

[![外部用戶端與權限設定](docs/screenshots/zh-TW/ai-clients.png)](docs/screenshots/zh-TW/ai-clients.png)

<a id="git-workspace"></a>

## Git 工作台

安裝 Git 後，在 **設定 → 一般** 開啟 **Git 整合**。此功能預設關閉，請僅在信任的存放庫中使用。開啟存放庫，按一下網址列旁的分支名稱。左側會分開列出已暫存及未暫存的檔案，右側顯示逐行差異。使用差異下方的按鈕，可切換到上一個或下一個有變更的檔案。

可逐一暫存檔案或取消暫存，填寫訊息並確認提交。也能查看提交記錄、建立或切換本機分支。設定上游分支後即可快轉拉取及推送。

[![Git 工作台的暫存區與檔案差異](docs/screenshots/zh-TW/git-workspace.png)](docs/screenshots/zh-TW/git-workspace.png)

## 設定與移轉

首次開啟時可選擇搜尋範圍，索引會在背景建立。前往 **設定 → 一般 → 快速設定** 可再次開啟圖文導覽，瞭解空間分析、MCP 連接與 Git。

<details>
<summary>快速設定 · 試試這些功能</summary>

<a href="docs/screenshots/zh-TW/quick-setup.png"><img src="docs/screenshots/zh-TW/quick-setup.png" alt="快速設定" width="100%"></a>

</details>

**一般設定與搜尋**

設定啟動位置、還原上次工作階段，或調整首頁顯示的內容。設定搜尋會顯示項目所屬的類別，選取結果即可跳到對應的控制項。

<a href="docs/screenshots/zh-TW/settings-general.png"><img src="docs/screenshots/zh-TW/settings-general.png" alt="一般設定中對齊的啟動選項與首頁開關" width="100%"></a>

**匯出與匯入設定**

從 **設定 → 診斷與復原 → 設定匯入與匯出** 匯出設定。換電腦後可還原偏好設定、書籤、檔案標籤、分割窗格、佈景主題和歷程記錄。

<a href="docs/screenshots/zh-TW/diagnostics-backup.png"><img src="docs/screenshots/zh-TW/diagnostics-backup.png" alt="匯出與匯入設定" width="100%"></a>

**系統檔案對話框助手**　開啟後，支援的應用程式可使用 FilesMate 開啟檔案、另存新檔和選擇資料夾。助手會沿用應用程式指定的位置和檔案類型篩選條件，也可以切回 Windows 對話方塊。

**匯入前備份**　FilesMate 會先備份本機的原始設定。登入認證、裝置配對和 Windows 授權由各台電腦分別管理。

## 下載與建置

適用於 **Windows 11 x64**。

- **安裝版** · 執行發行頁面中的 Windows x64 `.exe` 安裝程式。
- **可攜版** · 將 `*-Portable-x64.zip` 解壓縮到可寫入的資料夾，再開啟 `filesmate-rust.exe`。設定與搜尋索引會儲存在同一位置的 `FilesMateData` 資料夾。

FilesMate 以 Rust 開發，透過 GPUI 提供 GPU 加速介面。

[下載最新版](https://github.com/DieDust/FilesMate/releases/latest) · [從原始碼建置（英文）](docs/build.md) · [版本說明](release-notes/0.1.0-test-beta.20261226.polish446.md#繁體中文)

## 致謝

標籤圖示選擇器收錄 1,285 個 Kubai 線條圖示。儲存庫包含各圖示的 SVG 原始檔及 MIT 授權條款。

[圖示原始檔與授權（英文）](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [第三方授權聲明（英文）](THIRD-PARTY-NOTICES.md) · [參與貢獻（英文）](CONTRIBUTING.md) · [回報問題](https://github.com/DieDust/FilesMate/issues)
