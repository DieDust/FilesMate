<h1 align="center"><img src="crates/desktop/assets/brand-c.svg" width="34" alt=""> FilesMate</h1>

<p align="center"><a href="README.md">English</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a></p>

<p align="center">用 Rust 编写的 Windows 11 x64 开源文件管理器</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261225.polish440/FilesMate-Rust-Polish440-Upgrade-x64.exe">安装版</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261225.polish440/FilesMate-Polish440-Portable-x64.zip">便携版</a> ·
  <a href="release-notes/0.1.0-test-beta.20261225.polish440.md#简体中文">更新日志</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">全部版本</a> ·
  <a href="#下载与构建">构建指南</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/zh-CN/advanced-tabs-dark.png">
  <img src="docs/screenshots/zh-CN/advanced-tabs.png" width="100%" alt="雾蓝皮肤下，左右两栏分别固定项目和资料库，侧栏列出 WebDAV 和 SFTP 服务器">
</picture>

<table align="center">
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#分栏与文件夹标签页">分栏标签页</a></strong><br>两到四栏，独立切换文件夹</td>
    <td width="33%" align="center" valign="top"><strong><a href="#全局搜索与启动器">全局搜索</a></strong><br>Alt+空格搜文件、正文和应用</td>
    <td width="33%" align="center" valign="top"><strong><a href="#文件工具">文件工具</a></strong><br>空格预览、批量改名、查占用</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#文件传输">跨设备快传</a></strong><br>局域网互传，手机扫码收发</td>
    <td width="33%" align="center" valign="top"><strong><a href="#收纳与远程传输">收纳与远端</a></strong><br>跨目录收纳、WebDAV 和 SFTP</td>
    <td width="33%" align="center" valign="top"><strong><a href="#同名文件对比与撤销">对比与撤销</a></strong><br>对比同名文件，撤销替换</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#菜单书签与标签">菜单与书签</a></strong><br>调整工具栏，用标签整理文件</td>
    <td width="33%" align="center" valign="top"><strong><a href="#内置皮肤">内置皮肤</a></strong><br>六款皮肤，支持深浅色</td>
    <td width="33%" align="center" valign="top"><strong><a href="#设置与配置迁移">配置迁移</a></strong><br>换电脑时带上书签和标签页</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#space-analysis">磁盘空间分析</a></strong><br>按目录、类型和大文件查看占用</td>
    <td width="33%" align="center" valign="top"><strong><a href="#ai-clients">MCP 接入</a></strong><br>让外部客户端调用本地文件工具</td>
    <td width="33%" align="center" valign="top"><strong><a href="#git-workspace">Git 工作台</a></strong><br>查看差异、暂存、提交与切换分支</td>
  </tr>
</table>

## 分栏与文件夹标签页

左栏切换项目，右栏保留参考资料。在 **设置 → 常规 → 窗口与标签页** 开启 **高级标签页**，两到四栏都能各自保留一组文件夹。顶部标签和栏内标签可以独立改名，恢复上次会话时会保留这些名称。

- **固定与新开**　固定的文件夹排在本栏最前，重新展开时回到原栏。从固定标签进入其他文件夹会另开标签。按住 <kbd>Ctrl</kbd> 打开文件夹也能另开标签。
- **复制与移动**　双击栏内标签栏的空白处，复制当前文件夹标签。普通标签可以拖到其他分栏或窗口，拖动时悬停在目标标签上即可切换。
- **切换与找回**　<kbd>Ctrl+1</kbd> 至 <kbd>Ctrl+8</kbd> 切换到对应的顶部标签，<kbd>Ctrl+9</kbd> 跳到最后一个。主页的「最近使用」和「最近关闭」可分别开关，点选关闭过的标签即可重新打开。

点击顶部标签中的文件夹名即可切换分栏。各栏平分标签标题的字数上限，设为 0 时自动适应。 [查看三栏布局](docs/screenshots/zh-CN/split-panes-wide.png)

<a href="docs/screenshots/zh-CN/split-panes.png"><img src="docs/screenshots/zh-CN/split-panes.png" alt="四栏共用一个顶部标签，当前栏「调研」以蓝色突出显示" width="100%"></a>

<table>
<tr>
  <th width="50%">标签栏右键菜单</th>
  <th width="50%">地址栏与导航</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/tab-context-menu.png"><img src="docs/screenshots/zh-CN/tab-context-menu-detail.png" alt="顶部标签栏右键菜单中的标签页和窗口操作" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/address-bar.png"><img src="docs/screenshots/zh-CN/address-bar-detail.png" alt="地址栏与导航" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

右键点击标签可以固定、改名或恢复默认名称。在加号右边的空白处打开菜单，还能按组管理标签和窗口，一次关闭闲置至少五分钟的未固定标签。

</td>
<td valign="top">

按 <kbd>Ctrl+L</kbd> 编辑完整路径，或粘贴地址直接前往。鼠标侧键在当前分栏的历史中前进、后退，也可设置双击文件列表空白处返回上一级。

把文件拖到地址栏中的上级目录，同盘默认移动，跨盘默认复制。按住 <kbd>Ctrl</kbd> 复制，按住 <kbd>Shift</kbd> 移动。剪切后图标和文字会变淡，按 <kbd>Esc</kbd> 可取消剪切。

</td>
</tr>
</table>

## 全局搜索与启动器

只记得文档里的一句话时，可以直接搜正文。也可以只搜文件名，或同时搜索两者。结果会高亮显示受支持文档中的匹配段落，方便在打开前判断是哪一份。

<a href="docs/screenshots/zh-CN/global-search.png"><img src="docs/screenshots/zh-CN/global-search.png" alt="全局搜索同时显示文件名匹配和高亮的正文命中片段" width="100%"></a>

**筛选搜索结果**　文件夹和全局搜索都支持多选扩展名。在「筛选 → 扩展名」输入 `png pdf`，再点击需要的格式。菜单会显示已选项。点 **×** 只清空关键词，点「清除筛选」则保留关键词。

**切换窗口后**　全局文件名搜索完成后，切换到其他窗口或标签页会暂停结果列表的自动刷新。索引继续记录文件变化，切回来时再一起更新，无需重新输入关键词。

**本地盘与 NAS**　文件管理器和启动器共用本地 NTFS 文件名索引与正文索引。更换关键词、重启后都能复用已索引的内容。SMB 共享和映射盘离线时仍可查找已索引的文件名，打开文件时会核对实际路径。

**启动器**　按 <kbd>Alt+Space</kbd> 查找文件、文档正文和已安装的应用。按 <kbd>Enter</kbd> 打开所选结果，按 <kbd>Space</kbd> 预览支持的文件。没有选中时，操作作用于第一项。

<p align="center"><a href="docs/screenshots/zh-CN/launcher-search.png"><img src="docs/screenshots/zh-CN/launcher-search.png" alt="启动器的搜索结果和空格预览提示" width="100%"></a></p>

<table>
<tr>
  <th width="50%">命令面板</th>
  <th width="50%">常用目录直达</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/command-palette.png"><img src="docs/screenshots/zh-CN/command-palette-detail.png" alt="命令面板" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/quick-jump.png"><img src="docs/screenshots/zh-CN/quick-jump-detail.png" alt="常用目录直达" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

按 <kbd>Ctrl+K</kbd> 输入操作名。在当前文件夹打开终端、复制完整路径、切换分栏或计算校验值，都可以在这里完成。

</td>
<td valign="top">

按 <kbd>Ctrl+J</kbd> 搜索常用目录。输入 `#标签名` 或 `@书签名` 缩小范围，按 <kbd>Enter</kbd> 跳转，按 <kbd>Ctrl+Enter</kbd> 在新标签中打开。

</td>
</tr>
</table>

<a id="space-analysis"></a>

## 磁盘空间分析

右键驱动器或文件夹，选择 **磁盘空间分析**。越大的色块占用空间越多。顺着目录标题往下找，同一种扩展名的文件会使用相同颜色。悬停可查看完整路径，双击进入目录，按工具栏的后退或上一级返回。打开方式沿用你的文件夹设置。

- **查大文件**　切换到「按类型」看哪种文件最占空间，再到「大文件」定位具体文件。按 <kbd>Ctrl+F</kbd> 筛选当前结果，无需重新扫描。点击图例里的扩展名可查看对应文件，点后退返回原图。
- **读懂容量**　拖宽列表对照文件数和文件夹数。支持分配大小的磁盘还可对照文件大小与磁盘占用。「其余已用空间」包括没有计入文件树的空间，例如文件系统元数据。
- **边看边整理**　把分析标签页拖进分栏，与目标文件夹并排使用。新版 NTFS 服务可通过 MFT 分析整盘，普通文件夹支持并行扫描。按 <kbd>Esc</kbd> 取消。

[![空间分析的目录层级、大小和类型色块](docs/screenshots/zh-CN/space-analysis.png)](docs/screenshots/zh-CN/space-analysis.png)

## 文件传输

在 **设置 → 设备与传输** 中启用跨设备文件传输，再点 **打开快传窗口**。把窗口置顶，就能从不同文件夹拖入文件。

<table>
<tr>
  <th width="50%">局域网快传</th>
  <th width="50%">手机扫码收发</th>
</tr>
<tr>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/zh-CN/quick-transfer.png"><img src="docs/screenshots/zh-CN/quick-transfer.png" alt="快传窗口中已选中 Studio，三份旅行资料等待发送，下方列出 FilesMate 和 LocalSend 设备" width="100%"></a></td>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/zh-CN/qr-transfer.png"><img src="docs/screenshots/zh-CN/qr-transfer.png" alt="扫码页显示两份可下载的文件和手机发来的集合时间，二维码仅作演示" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

选择一台或多台运行 FilesMate 或 LocalSend 的设备，拖入文件或文件夹即可发送。切到「每次询问」，可以先核对清单和接收目录，再点「立即发送」。

</td>
<td valign="top">

手机与电脑连入同一局域网，用手机扫描快传窗口里的二维码。无需安装应用，就能在浏览器里上传照片、下载文件，或与电脑互发文字和链接。

</td>
</tr>
</table>

从文件列表重新发起扫码分享会替换上一批文件。要追加文件，可在扫码窗口点击添加或直接拖入。电脑上追加文件后，手机网页会自动更新，无需重新扫码。传输卡片显示进度，完成后可在 **操作记录** 中查看结果。文件多时，可以在手机上翻页、跳到指定页，或一次下载全部文件的 ZIP 压缩包。

## 内置皮肤

<table>
<tr>
  <th width="50%">雾蓝</th>
  <th width="50%">暖纸</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/advanced-tabs.png"><img src="docs/screenshots/zh-CN/skin-mist-blue-detail.png" alt="FilesMate · 雾蓝 · 浅色" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/skin-warm-paper-light.png"><img src="docs/screenshots/zh-CN/skin-warm-paper-detail.png" alt="FilesMate · 暖纸 · 浅色" width="100%"></a></td>
</tr>
<tr>
  <th width="50%">灰色</th>
  <th width="50%">Windows 11</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/skin-gray-light.png"><img src="docs/screenshots/zh-CN/skin-gray-detail.png" alt="FilesMate · 灰色 · 浅色" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/skin-explorer-light.png"><img src="docs/screenshots/zh-CN/skin-explorer-detail.png" alt="FilesMate · Windows 11 · 浅色" width="100%"></a></td>
</tr>
</table>

在 **设置 → 外观** 中切换皮肤。Windows 11 默认使用系统图标，可单独更换。 [查看 Windows 11 深色效果](docs/screenshots/zh-CN/skin-explorer-dark.png)

## 文件工具

**快速预览**

按 <kbd>Space</kbd> 查看文档、图片、音频和视频。阅读 Markdown 时可按目录跳转，查看 PDF 时可点缩略图翻页。按 <kbd>Alt+P</kbd> 打开右侧预览面板。

<a href="docs/screenshots/zh-CN/quick-preview.png"><img src="docs/screenshots/zh-CN/quick-preview.png" alt="快速预览中带目录的 Markdown 文档" width="100%"></a>

**批量重命名**

先设置编号与命名规则，对照原文件名和拟定名称，确认后再应用到所选文件。

<a href="docs/screenshots/zh-CN/batch-rename.png"><img src="docs/screenshots/zh-CN/batch-rename.png" alt="批量重命名里的原名和编号后的拟定名称" width="100%"></a>

<table>
<tr>
  <th width="50%">谁在占用</th>
  <th width="50%">文件树</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/lock-owners.png"><img src="docs/screenshots/zh-CN/lock-owners.png" alt="展开占用进程后显示的文件路径列表" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/zh-CN/tree-view.png"><img src="docs/screenshots/zh-CN/tree-view.png" alt="带有连续连接线的多层文件树" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

遇到文件无法移动或删除时，查看哪些进程打开了文件或文件夹。展开进程核对路径，再决定是否请求解除占用。

</td>
<td valign="top">

在当前列表中逐层展开文件夹，保留上下文。可以在设置中开关各层之间的连接线。

</td>
</tr>
</table>

- **图片与媒体**　滚轮切换同目录图片，自动跳过其他文件。按住 <kbd>Ctrl</kbd> 滚动可缩放。音视频预览支持同目录播放列表。
- **压缩包**　在快速预览中查看 ZIP 内容，再选择解压到哪里。
- **文件校验**　计算 MD5、SHA-1、SHA-256 或 SHA-512，粘贴发布方提供的校验值进行比对。

### 同名文件对比与撤销

批量复制遇到同名文件时，逐项检查冲突，左右对照新旧文本，再决定跳过、替换或保留两份。在同一目录复制时会自动生成带编号的副本。

<p align="center"><a href="docs/screenshots/zh-CN/file-conflicts.png"><img src="docs/screenshots/zh-CN/file-conflicts.png" alt="同名项目清单和文本新旧双栏对照" width="100%"></a></p>

操作记录按项目保留结果，支持撤销的替换可以在这里还原。关闭窗口时为下次会话保留的标签不会计为手动关闭。

## 收纳与远程传输

**收纳**

把不同目录的文件拖到收纳栏，或点「加入所选」。切到目标目录后可全选并一起复制或移动。双击打开项目，移出收纳会保留原文件。

<a href="docs/screenshots/zh-CN/collection.png"><img src="docs/screenshots/zh-CN/collection.png" alt="收纳栏中的三份文件分别来自项目和资料库" width="100%"></a>

**远端文件抽屉**

从主页或文件夹打开远端分栏，并排浏览本机与已连接的设备、WebDAV 或 SFTP 目录。栏宽不足时，类型、大小和日期会移到文件名下方。

把远端文件的完整路径粘贴到远端地址栏，按 Enter 即可下载到本机当前文件夹。粘贴文件夹路径仍会打开目录。

<a href="docs/screenshots/zh-CN/remote-drawer.png"><img src="docs/screenshots/zh-CN/remote-drawer.png" alt="本地项目与 WebDAV 目录并排显示，右键菜单提供复制路径、编辑路径和粘贴并转向" width="100%"></a>

- **拖放落点**　拖到高亮的文件夹时存进该文件夹，拖到列表留白处则存入当前目录。
- **连接设备与服务器**　在快传窗口点 **＋** 添加固定 IP、WebDAV 或 SFTP 服务器。连接后可在远端分栏中浏览和传输文件。上传文件夹时会保留子目录。目标位置已有同名文件时，新文件会自动加上序号，例如 `报告 (2).pdf`，原文件保留。
- **远程路径**　右键点击远程地址栏可复制、编辑路径，或选择「粘贴并转向」。长路径在窄栏中省略中间部分，复制时仍得到完整路径。

## 菜单、书签与标签

右键菜单优先显示 Windows 扩展自带的图标。扩展未提供图标时，使用 FilesMate 的默认菜单图标。

<a href="docs/screenshots/zh-CN/menu-details.png"><img src="docs/screenshots/zh-CN/menu-details.png" alt="侧边栏快捷入口、文件右键菜单、缩略图显示选项和系统托盘菜单" width="100%"></a>

**右键菜单编辑**

调整命令的顺序、可见性和子菜单结构，把常用操作放在前面。需要扩展命令时可打开完整 Windows 右键菜单。

<a href="docs/screenshots/zh-CN/context-menu-editor.png"><img src="docs/screenshots/zh-CN/context-menu-editor.png" alt="显示命令和子菜单的右键菜单编辑器" width="100%"></a>

**工具栏布局**

重新排列分组和按钮，修改按钮名称时实时预览，按自己的习惯安排新建、排序和视图等入口。

<a href="docs/screenshots/zh-CN/toolbar-layout.png"><img src="docs/screenshots/zh-CN/toolbar-layout.png" alt="工具栏布局" width="100%"></a>

**书签与访问历史**

用多级文件夹整理书签，把常用位置放到书签栏。管理书签和访问历史时可以拖动框选，按 <kbd>Alt+A</kbd> 全选筛选结果。

<a href="docs/screenshots/zh-CN/bookmarks.png"><img src="docs/screenshots/zh-CN/bookmarks.png" alt="书签设置中左对齐的一级分类与嵌套文件夹" width="100%"></a>

**标签与图标**

用颜色和分类整理文件标签。为每类选一个 Kubai 线条图标，便于从侧栏辨认不同项目。

<a href="docs/screenshots/zh-CN/tag-icons.png"><img src="docs/screenshots/zh-CN/tag-icons.png" alt="标签与图标" width="100%"></a>

<a id="ai-clients"></a>

## MCP 接入

FilesMate 不内置 AI，也不会自动为客户端添加配置。需要时，可以通过 MCP 把本地文件工具提供给你选择的外部 AI 客户端。

打开 **设置 → MCP 接入**，勾选客户端，点击 **接入所选**。重启所选客户端并按提示授权，然后在那个客户端中提出需求。客户端和模型决定何时调用工具。

有些客户端会在会话开始时启动后台进程 `filesmate-rust.exe --mcp`，用于获取工具列表。列出工具不会扫描磁盘。首次调用工具或读取资源时才校验已安装的主程序。同一连接复用校验结果，空闲时只等待请求。升级时安装程序会断开当前副本的 MCP 连接。如果客户端没有自动重连，可以重新连接或重启客户端。

**Skill 更新**　原地升级后首次启动 FilesMate，会为仍由本安装管理的客户端更新未经修改的 Skill，保留原语言。自行修改过的内容和已断开的接入保持原样。重启客户端即可重新加载。

- **查找与分析**　试试“在文稿中找文件名含期末试卷的文档”或“查找下载目录中内容相同的文件”。支持按正文搜索、目录树、空间分析、SHA-256 查重和文件占用检查。
- **组合搜索**　试试“在下载和文稿里找历史真题，排除模拟题，按文件夹列出数量”。按名称搜索优先用已有索引。需要核实未索引的文件时用 `use_index:false`。目录树的 `compact:true` 保留层级和字节数，文件样例不全时会标明。
- **查找正文**　先限定目录和格式，再检查 UTF-8 文本、DOCX、XLSX、PPTX、PDF 文字层和书签。命中时提供摘要，PDF 有页码时会标出。扫描件可按需启用 Windows 本机 OCR。无法读取或超出提取范围的文件会计入跳过项。
- **分析占用**　一次扫描可同时列出清理候选。同一连接中，搜索和空间快照按大小保留 30、60 或 120 秒，可查看预计占用和剩余时间。任务结束时可用 `release_snapshot` 主动释放，内存不足时也会提前回收。
- **联动窗口**　允许窗口联动后，可以询问当前标签页、定位文件或打开预览。也可查询标签、收纳箱和回收站。
- **按标签查找**　试试“找出带有复习标签的文件”。`tags_manage` 支持分页查询。预演本地复制和移动时不会向远端发送文件。
- **客户端权限**　在「设置 → MCP 接入 → 权限」中为每个客户端选择「只读」或「可读写」。新建文件夹、复制、移动和重命名可分别开启自动执行。未限定目录时，自动操作适用于客户端有权访问的本地磁盘。限定目录后，来源和目标都在范围内才能自动执行。覆盖和还原始终需要确认。
- **批量确认**　多个请求会汇总到同一个可缩放窗口。只要保持连接，就能稍后回来逐项核对。询问进度时，客户端可用原任务编号查询结果，避免重复提交。
- **确认回收**　删除默认关闭。先让客户端预演清理，确有需要时再为它打开「允许请求移入回收站」。在 FilesMate 核对路径，取消勾选要保留的项目。即使开启自动操作，每次回收也需要本人确认。结果及可用的撤销操作见操作记录。手动配置的 `--read-only` 禁止修改，可用 `--allowed-root` 限定文件操作范围。

**可检测的客户端**　Codex · Claude Code · Cursor · Gemini CLI · Antigravity · OpenCode · WorkBuddy · GitHub Copilot · Kivio · DeepSeek Harness

请先退出 Kivio。接入后重启 Kivio，如有需要，在其中开启工具。 DeepSeek Harness 的接入对当前用户的所有配置档生效。

[![外部客户端与权限设置](docs/screenshots/zh-CN/ai-clients.png)](docs/screenshots/zh-CN/ai-clients.png)

<a id="git-workspace"></a>

## Git 工作台

安装 Git 后，在 **设置 → 常规** 启用 **Git 集成**。默认关闭，仅在信任的仓库中开启。打开仓库，点击地址栏旁的分支名称。左侧区分已暂存和未暂存的文件，右侧显示逐行差异。点击差异下方的「上一个文件」或「下一个文件」，依次检查改动。

可按文件暂存或取消暂存，填写说明并确认提交。也可查看提交记录、新建或切换本地分支。有上游分支时，支持快进拉取和推送。

[![Git 工作台中的暂存区和文件差异](docs/screenshots/zh-CN/git-workspace.png)](docs/screenshots/zh-CN/git-workspace.png)

## 设置与配置迁移

首次打开时可以选搜索范围，索引在后台建立。到 **设置 → 常规 → 快速设置** 可重新打开图文导览，了解空间分析、MCP 接入和 Git。

<details>
<summary>快速设置 · 试试这些功能</summary>

<a href="docs/screenshots/zh-CN/quick-setup.png"><img src="docs/screenshots/zh-CN/quick-setup.png" alt="快速设置" width="100%"></a>

</details>

**常规设置与搜索**

设置启动位置、恢复上次会话，或调整主页显示的内容。搜索设置时，结果会显示所属分类，选中后可直接跳转到对应控件。

<a href="docs/screenshots/zh-CN/settings-general.png"><img src="docs/screenshots/zh-CN/settings-general.png" alt="常规设置中对齐显示的启动选项和主页开关" width="100%"></a>

**设置导入与导出**

在 **设置 → 诊断与恢复 → 设置导入与导出** 导出设置。换电脑后可恢复设置、书签、文件标签、分栏会话、皮肤和历史记录。

<a href="docs/screenshots/zh-CN/diagnostics-backup.png"><img src="docs/screenshots/zh-CN/diagnostics-backup.png" alt="设置导入与导出" width="100%"></a>

**系统文件对话框助手**　开启后，受支持应用的打开、另存为和选择文件夹窗口可以使用 FilesMate。助手沿用应用指定的位置和文件类型筛选，也可以随时切回 Windows 对话框。

**导入前备份**　FilesMate 会先备份本机原配置。登录凭证、设备配对和 Windows 授权由各台电脑分别管理。

## 下载与构建

适用于 **Windows 11 x64**。

- **安装版** · 运行发布页中的 Windows x64 `.exe` 安装程序。
- **便携版** · 将 `*-Portable-x64.zip` 解压到可写入的文件夹，打开 `filesmate-rust.exe`。设置和搜索索引保存在同目录的 `FilesMateData` 文件夹中。

FilesMate 使用 Rust 开发，通过 GPUI 提供 GPU 加速界面。

[下载最新版](https://github.com/DieDust/FilesMate/releases/latest) · [从源码构建](docs/build.md) · [版本说明](release-notes/0.1.0-test-beta.20261225.polish440.md#简体中文)

## 致谢

标签图标选择器内置了 1,285 个 Kubai 线条图标。仓库包含各图标的 SVG 源文件和 MIT 许可证。

[图标源文件与许可证](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [第三方声明](THIRD-PARTY-NOTICES.md) · [参与贡献](CONTRIBUTING.md) · [反馈问题](https://github.com/DieDust/FilesMate/issues)
