<h1 align="center"><img src="crates/desktop/assets/brand.png" width="34" alt=""> FilesMate</h1>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <strong>日本語</strong></p>

<p align="center">Windows 11 x64 向けのオープンソースのファイルマネージャー。分割表示、全文検索、リモート転送に対応しています。</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Rust-Polish390-Upgrade-x64.exe">インストーラー</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261212.polish390/FilesMate-Polish390-Portable-x64.zip">ZIP 版</a> ·
  <a href="release-notes/0.1.0-test-beta.20261212.polish390.md#日本語">更新履歴</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">全リリース</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/ja-JP/advanced-tabs-dark.png">
  <img src="docs/screenshots/ja-JP/advanced-tabs.png" width="100%" alt="企画と資料室を左右に並べ、各ペインにフォルダータブを固定した画面">
</picture>

## フォルダーを並べて作業する

**設定 → 全般 → ウィンドウとタブ** で **高度なタブ機能** を有効にすると、右側に資料を開いたまま、左側で作業中のフォルダーを切り替えられます。上部のタブと各ペインのタブには個別に名前を付けられ、セッションを復元すると名前も戻ります。

<table>
<tr>
<td width="50%" valign="top">

**コレクション**

<a href="docs/screenshots/ja-JP/collection.png"><img src="docs/screenshots/ja-JP/collection.png" width="100%" alt="企画と資料室のファイルを集めたダークモードのコレクション"></a>

複数のフォルダーからファイルを集め、まとめてコピーや移動ができます。コレクションから外しても元のファイルは残ります。

</td>
<td width="50%" valign="top">

**リモートドロワー**

<a href="docs/screenshots/ja-JP/remote-drawer.png"><img src="docs/screenshots/ja-JP/remote-drawer.png" width="100%" alt="ローカルと WebDAV のフォルダーを並べてリモートのアドレスバーを右クリックした画面"></a>

ローカルとリモートの間でファイルをドラッグして転送できます。アドレスバーを右クリックすると、パスをコピー・編集したり、貼り付けて移動したりできます。

</td>
</tr>
</table>

## よく使う操作

- **検索とプレビュー**　<kbd>Alt</kbd> + <kbd>Space</kbd> でファイル名、文書の本文、アプリを検索します。対応形式のファイルを選んで <kbd>Space</kbd> を押すとプレビューできます。
- **タブの切り替えと復元**　<kbd>Ctrl</kbd> + <kbd>1</kbd> ～ <kbd>8</kbd> で先頭から 8 番目までのタブに、<kbd>Ctrl</kbd> + <kbd>9</kbd> で最後のタブに移動します。**ホーム → 最近閉じたタブ** から開き直せます。
- **変更内容の確認**　一括で名前を変更する前に新しい名前を確認できます。同名ファイルは左右に並べて比較でき、対応する操作は履歴から元に戻せます。
- **設定の移行**　**設定 → ファイルとフォルダー → バックアップと安全** で設定をエクスポートし、別の PC でブックマーク、タグ、タブ、スキン、履歴を復元できます。インポート前に現在の設定を自動でバックアップします。

---

ZIP 版はインストール不要です。書き込み可能なフォルダーに展開し、<code>filesmate-rust.exe</code> を実行します。設定と検索インデックスは隣の <code>FilesMateData</code> フォルダーに保存されます。

[ビルド手順 (Rust / GPUI)](docs/build.md) · [開発への参加](CONTRIBUTING.md) · [問題を報告](https://github.com/DieDust/FilesMate/issues) · [Apache-2.0](LICENSE) · [サードパーティの表記](THIRD-PARTY-NOTICES.md) · [Kubai アイコンのライセンス](crates/desktop/assets/kubai-tag-icons/README.md)
