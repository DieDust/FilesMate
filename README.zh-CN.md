# FilesMate

[English](README.md) · **简体中文** · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md)

FilesMate 是面向 Windows 11 x64 的开源文件管理器，提供 Windows 文件资源管理器之外的选择。使用 Rust 编写，以 GPUI 实现 GPU 加速界面。支持标签页、双窗格分屏、文件树、NTFS 文件名索引、文档正文搜索、快速预览和批量重命名。

## 内置皮肤

| 雾蓝 · 浅色 | 暖纸 · 浅色 |
| :--- | :--- |
| <a href="docs/screenshots/zh-CN/skin-mist-blue-light.png"><img src="docs/screenshots/zh-CN/skin-mist-blue-light.png" alt="雾蓝浅色皮肤下的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-CN/skin-warm-paper-light.png"><img src="docs/screenshots/zh-CN/skin-warm-paper-light.png" alt="暖纸浅色皮肤下的 FilesMate" width="340"></a> |
| **雾蓝 · 深色** | **暖纸 · 深色** |
| <a href="docs/screenshots/zh-CN/skin-mist-blue-dark.png"><img src="docs/screenshots/zh-CN/skin-mist-blue-dark.png" alt="雾蓝深色皮肤下的 FilesMate" width="340"></a> | <a href="docs/screenshots/zh-CN/skin-warm-paper-dark.png"><img src="docs/screenshots/zh-CN/skin-warm-paper-dark.png" alt="暖纸深色皮肤下的 FilesMate" width="340"></a> |

……更多皮肤和自定义配色可在 **设置 → 外观** 中使用。

## 浏览与搜索

<table>
<tr><th colspan="2" align="left">标签页与分屏</th></tr>
<tr><td colspan="2"><a href="docs/screenshots/zh-CN/split-panes.png"><img src="docs/screenshots/zh-CN/split-panes-wide.png" alt="同一窗口中并排展示两个文件夹" width="702"></a></td></tr>
<tr><td colspan="2">并排浏览两个文件夹，也可以把标签页拖到另一个窗口。</td></tr>
<tr><th width="340" align="left">可编辑地址栏</th><th width="340" align="left">全局搜索</th></tr>
<tr><td width="340"><a href="docs/screenshots/zh-CN/address-bar.png"><img src="docs/screenshots/zh-CN/address-bar.png" alt="选中完整路径的可编辑地址栏" width="340"></a></td><td width="340"><a href="docs/screenshots/zh-CN/global-search.png"><img src="docs/screenshots/zh-CN/global-search.png" alt="全局搜索窗口中的文件名匹配结果" width="340"></a></td></tr>
<tr><td width="340">按 <kbd>Ctrl+L</kbd> 编辑完整路径或粘贴要前往的位置。</td><td width="340">按 <kbd>Alt+Space</kbd> 搜索已索引的文件名，也可在完整搜索页检索文档正文。</td></tr>
</table>

## 自定义工作区

| 右键菜单编辑 | 自定义工具栏 |
| :--- | :--- |
| <a href="docs/screenshots/zh-CN/context-menu-editor.png"><img src="docs/screenshots/zh-CN/context-menu-editor.png" alt="显示菜单命令和子菜单的右键菜单编辑器" width="340"></a> | <a href="docs/screenshots/zh-CN/toolbar-layout.png"><img src="docs/screenshots/zh-CN/toolbar-layout.png" alt="带有实时预览和命令分组的工具栏编辑器" width="340"></a> |
| 调整命令的顺序、可见性和子菜单结构。 | 重新排列工具栏分组和按钮，实时预览标签修改。 |
| **书签** | **标签与图标** |
| <a href="docs/screenshots/zh-CN/bookmarks.png"><img src="docs/screenshots/zh-CN/bookmarks.png" alt="设置中的文件夹书签分组" width="340"></a> | <a href="docs/screenshots/zh-CN/tag-icons.png"><img src="docs/screenshots/zh-CN/tag-icons.png" alt="包含 Kubai 线条图标的标签图标选择器" width="340"></a> |
| 给常用文件夹分组，再把需要的位置放到书签栏。 | 按类别管理标签，并为每类标签选择 Kubai 线条图标。 |

## 文件工具

| 快速预览 | 批量重命名 |
| :--- | :--- |
| <a href="docs/screenshots/zh-CN/quick-preview.png"><img src="docs/screenshots/zh-CN/quick-preview.png" alt="快速预览中带目录的 Markdown 文档" width="340"></a> | <a href="docs/screenshots/zh-CN/batch-rename.png"><img src="docs/screenshots/zh-CN/batch-rename.png" alt="批量重命名里的原名和编号后的拟定名称" width="340"></a> |
| 按 **空格** 预览受支持的文档、图片和音频。 | 先预览编号与命名规则的效果，再对选中的文件应用更名。 |
| **谁在占用** | **文件树** |
| <a href="docs/screenshots/zh-CN/lock-owners.png"><img src="docs/screenshots/zh-CN/lock-owners.png" alt="展开占用进程后显示的文件路径列表" width="340"></a> | <a href="docs/screenshots/zh-CN/tree-view.png"><img src="docs/screenshots/zh-CN/tree-view.png" alt="带有连续连接线的多层文件树" width="340"></a> |
| 查看哪些进程正在占用文件或文件夹，并请求解除占用。 | 在当前视图展开文件夹，可在设置里控制是否显示连接线。 |

## 下载与构建

适用于 **Windows 11 x64**。

- **安装版** · 运行发布页中的 Windows x64 `.exe` 安装程序。
- **便携版** · 将 `*-Portable-x64.zip` 解压到可写入的文件夹，打开 `filesmate-rust.exe`。设置和搜索索引保存在同目录的 `FilesMateData` 文件夹中。

[下载最新版](https://github.com/DieDust/FilesMate/releases/latest) · [从源码构建](docs/build.md) · [版本说明](release-notes/0.1.0-test-beta.20261201.polish246.md#简体中文)

## 致谢

标签图标选择器内置了 1,285 个 Kubai 线条图标。仓库包含各图标的 SVG 源文件和 MIT 许可证。

[图标源文件与许可证](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [第三方声明](THIRD-PARTY-NOTICES.md) · [参与贡献](CONTRIBUTING.md) · [反馈问题](https://github.com/DieDust/FilesMate/issues)
