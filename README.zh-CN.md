<h1 align="center"><img src="crates/desktop/assets/brand.png" width="34" alt=""> FilesMate</h1>

<p align="center"><a href="README.md">English</a> · <strong>简体中文</strong> · <a href="README.zh-TW.md">繁體中文</a> · <a href="README.ja.md">日本語</a></p>

<p align="center">Windows 11 x64 开源文件管理器，支持独立分栏、全文搜索和远程传输。</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Rust-Polish390-Upgrade-x64.exe">下载安装版</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Polish390-Portable-x64.zip">便携版 ZIP</a> ·
  <a href="release-notes/0.1.0-test-beta.20261212.polish390.md#简体中文">更新日志</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">全部版本</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/zh-CN/advanced-tabs-dark.png">
  <img src="docs/screenshots/zh-CN/advanced-tabs.png" width="100%" alt="项目与资料库并排显示，每栏都有独立的文件夹标签页">
</picture>

## 并排整理文件

在 **设置 → 常规 → 窗口与标签页** 开启**高级标签页**。在左栏切换项目时，右栏可以一直显示参考资料。顶部标签和栏内标签可以分别改名，恢复上次会话时会保留名称。

<table>
<tr>
<td width="50%" valign="top">

**收纳**

<a href="docs/screenshots/zh-CN/collection.png"><img src="docs/screenshots/zh-CN/collection.png" width="100%" alt="深色模式下，收纳栏列出了来自项目和资料库的三个文件"></a>

把不同目录的文件加入收纳，再一起复制或移动。移出收纳不会删除原文件。

</td>
<td width="50%" valign="top">

**远端文件抽屉**

<a href="docs/screenshots/zh-CN/remote-drawer.png"><img src="docs/screenshots/zh-CN/remote-drawer.png" width="100%" alt="本地项目与 WebDAV 目录并排显示，右键菜单提供复制路径、编辑路径和粘贴并转向"></a>

在本地与远端之间拖放文件。右键点击远程地址栏，可以复制路径、编辑路径或粘贴并转向。

</td>
</tr>
</table>

## 常用操作

- **搜索和预览**　按 <kbd>Alt</kbd> + <kbd>Space</kbd> 查找文件、文档正文或应用。选中文件后按 <kbd>Space</kbd> 预览支持的格式。
- **切换和恢复标签**　用 <kbd>Ctrl</kbd> + <kbd>1</kbd> 至 <kbd>8</kbd> 切换顶部标签，<kbd>Ctrl</kbd> + <kbd>9</kbd> 跳到最后一个。从 **主页 → 最近关闭** 找回误关的标签。
- **核对文件改动**　批量改名前预览新名称，遇到同名文件时并排比较内容。支持撤销的操作可在操作记录中还原。
- **迁移配置**　在 **设置 → 文件与文件夹 → 备份与安全** 导出配置，换机后可恢复书签、标签、会话、皮肤和历史记录。导入前会自动备份当前配置。

---

使用便携版时，解压到可写目录，运行 <code>filesmate-rust.exe</code>。设置和索引保存在旁边的 <code>FilesMateData</code> 目录。

[源码构建 (Rust / GPUI)](docs/build.md) · [参与贡献](CONTRIBUTING.md) · [反馈问题](https://github.com/DieDust/FilesMate/issues) · [Apache-2.0](LICENSE) · [第三方声明](THIRD-PARTY-NOTICES.md) · [Kubai 图标许可](crates/desktop/assets/kubai-tag-icons/README.md)
