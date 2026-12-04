# FilesMate

[English](README.md) · **简体中文** · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md)

FilesMate 是面向 Windows 11 x64 的开源文件管理器，提供 Windows 文件资源管理器之外的选择。使用 Rust 编写，以 GPUI 实现 GPU 加速界面。

## 分栏与文件夹标签页

在 **设置 → 常规 → 窗口与标签页** 开启 **高级标签页**，每个分栏就有自己的文件夹标签栏。固定的文件夹标签排在该栏最前面，重新展开分栏时会回到原栏位。从固定标签打开其他文件夹时，会另开一个标签页。

<a href="docs/screenshots/zh-CN/advanced-tabs.png"><img src="docs/screenshots/zh-CN/advanced-tabs.png" alt="左右分栏各有独立的文件夹标签栏，固定标签排在前面" width="702"></a>

双击分栏标签栏的空白处，可以复制当前文件夹标签。按住 <kbd>Ctrl</kbd>，用平常的点击方式打开文件夹，即可新建标签。普通标签可拖到另一个窗口。

## 全局搜索与启动器

可以只搜文件名、只搜文档正文，也可以同时搜索两者。全局搜索会高亮显示受支持文档中的命中片段。文件管理器和启动器共用本地的 NTFS 文件名索引与正文索引，换词或重启后都可以复用已索引的正文。

<a href="docs/screenshots/zh-CN/global-search.png"><img src="docs/screenshots/zh-CN/global-search.png" alt="全局搜索同时显示文件名匹配和高亮的正文命中片段" width="702"></a>

按 <kbd>Alt+Space</kbd> 打开启动器，可以查找文件、文档正文和已安装的应用。按 <kbd>Enter</kbd> 打开首项或当前选中项。文件格式受支持时，按 <kbd>Space</kbd> 可预览首项或当前选中的文件。

<a href="docs/screenshots/zh-CN/launcher-search.png"><img src="docs/screenshots/zh-CN/launcher-search.png" alt="启动器的搜索结果和空格预览提示" width="480"></a>

## 菜单、书签与设置

| 右键菜单编辑 | 标签栏右键菜单 |
| :--- | :--- |
| <a href="docs/screenshots/zh-CN/context-menu-editor.png"><img src="docs/screenshots/zh-CN/context-menu-editor.png" alt="显示命令和子菜单的右键菜单编辑器" width="340"></a> | <a href="docs/screenshots/zh-CN/tab-context-menu.png"><img src="docs/screenshots/zh-CN/tab-context-menu.png" alt="顶部标签栏右键菜单中的标签页和窗口操作" width="340"></a> |
| 调整命令的顺序、可见性和子菜单结构。 | 右键点击标签即可固定。加号右侧也能打开菜单，标签和窗口操作分组显示，可批量关闭闲置至少五分钟的未固定标签。 |
| **书签** | **常规设置与搜索** |
| <a href="docs/screenshots/zh-CN/bookmarks.png"><img src="docs/screenshots/zh-CN/bookmarks.png" alt="书签设置中左对齐的一级分类与嵌套文件夹" width="340"></a> | <a href="docs/screenshots/zh-CN/settings-general.png"><img src="docs/screenshots/zh-CN/settings-general.png" alt="常规设置中对齐显示的启动选项和主页开关" width="340"></a> |
| 用多级文件夹整理书签，把常用位置放到书签栏。管理书签和访问历史时，可以拖拽框选，也可用 <kbd>Alt+A</kbd> 全选筛选后的结果。 | 启动选项和主页开关统一对齐。搜索设置时，结果会显示所属分类，选中后可跳转到对应控件。 |

- 重新排列工具栏分组和按钮，实时预览名称修改。[工具栏布局](docs/screenshots/zh-CN/toolbar-layout.png)
- 按类别管理标签，并为每类标签选择 Kubai 线条图标。[标签与图标](docs/screenshots/zh-CN/tag-icons.png)
- 按 <kbd>Ctrl+L</kbd> 编辑完整路径或粘贴要前往的位置。[地址栏](docs/screenshots/zh-CN/address-bar.png)

## 内置皮肤

| 雾蓝 · 浅色 | 暖纸 · 浅色 |
| :--- | :--- |
| <a href="docs/screenshots/zh-CN/skin-mist-blue-light.png"><img src="docs/screenshots/zh-CN/skin-mist-blue-light.png" alt="雾蓝浅色皮肤下的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-CN/skin-warm-paper-light.png"><img src="docs/screenshots/zh-CN/skin-warm-paper-light.png" alt="暖纸浅色皮肤下的 FilesMate" width="340"></a> |
| **雾蓝 · 深色** | **暖纸 · 深色** |
| <a href="docs/screenshots/zh-CN/skin-mist-blue-dark.png"><img src="docs/screenshots/zh-CN/skin-mist-blue-dark.png" alt="雾蓝深色皮肤下的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-CN/skin-warm-paper-dark.png"><img src="docs/screenshots/zh-CN/skin-warm-paper-dark.png" alt="暖纸深色皮肤下的 FilesMate" width="340"></a> |

……更多皮肤和自定义配色可在 **设置 → 外观** 中使用。

## 文件工具

| 快速预览 | 批量重命名 |
| :--- | :--- |
| <a href="docs/screenshots/zh-CN/quick-preview.png"><img src="docs/screenshots/zh-CN/quick-preview.png" alt="快速预览中带目录的 Markdown 文档" width="340"></a> | <a href="docs/screenshots/zh-CN/batch-rename.png"><img src="docs/screenshots/zh-CN/batch-rename.png" alt="批量重命名里的原名和编号后的拟定名称" width="340"></a> |
| 按 **空格** 预览受支持的文档、图片和音频。 | 先预览编号与命名规则的效果，再对选中的文件应用更名。 |
| **谁在占用** | **文件树** |
| <a href="docs/screenshots/zh-CN/lock-owners.png"><img src="docs/screenshots/zh-CN/lock-owners.png" alt="展开占用进程后显示的文件路径列表" width="340"></a> | <a href="docs/screenshots/zh-CN/tree-view.png"><img src="docs/screenshots/zh-CN/tree-view.png" alt="带有连续连接线的多层文件树" width="340"></a> |
| 查看哪些进程正在占用文件或文件夹，并请求解除占用。 | 在当前视图展开文件夹，可在设置里控制是否显示连接线。 |

批量操作时可逐项查看同名冲突，并排对照新旧版本。操作记录保留每一项的结果，符合条件的替换可在这里撤销。

<a href="docs/screenshots/zh-CN/file-conflicts.png"><img src="docs/screenshots/zh-CN/file-conflicts.png" alt="同名项目清单和文本新旧双栏对照" width="600"></a>

## 下载与构建

适用于 **Windows 11 x64**。

- **安装版** · 运行发布页中的 Windows x64 `.exe` 安装程序。
- **便携版** · 将 `*-Portable-x64.zip` 解压到可写入的文件夹，打开 `filesmate-rust.exe`。设置和搜索索引保存在同目录的 `FilesMateData` 文件夹中。

[下载最新版](https://github.com/DieDust/FilesMate/releases/latest) · [从源码构建](docs/build.md) · [版本说明](release-notes/0.1.0-test-beta.20261205.polish296.md#简体中文)

## 致谢

标签图标选择器内置了 1,285 个 Kubai 线条图标。仓库包含各图标的 SVG 源文件和 MIT 许可证。

[图标源文件与许可证](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [第三方声明](THIRD-PARTY-NOTICES.md) · [参与贡献](CONTRIBUTING.md) · [反馈问题](https://github.com/DieDust/FilesMate/issues)
