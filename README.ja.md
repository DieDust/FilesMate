# FilesMate

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · **日本語**

FilesMate は Windows 11 x64 向けのオープンソースファイルマネージャーです。Rust で開発し、GPU アクセラレーションに対応する GPUI で画面を描画します。タブ・分割ペイン・フォルダーツリーで閲覧でき、NTFS のファイル名検索、文書の本文検索、クイックプレビュー、一括名前変更に対応しています。

## テーマ

| ミストブルー · ライト | ウォームペーパー · ライト |
| :--- | :--- |
| <a href="docs/screenshots/ja-JP/skin-mist-blue-light.png"><img src="docs/screenshots/ja-JP/skin-mist-blue-light.png" alt="ミストブルーのライトテーマを適用した FilesMate" width="340"></a> | <a href="docs/screenshots/ja-JP/skin-warm-paper-light.png"><img src="docs/screenshots/ja-JP/skin-warm-paper-light.png" alt="ウォームペーパーのライトテーマを適用した FilesMate" width="340"></a> |
| **ミストブルー · ダーク** | **ウォームペーパー · ダーク** |
| <a href="docs/screenshots/ja-JP/skin-mist-blue-dark.png"><img src="docs/screenshots/ja-JP/skin-mist-blue-dark.png" alt="ミストブルーのダークテーマを適用した FilesMate" width="340"></a> | <a href="docs/screenshots/ja-JP/skin-warm-paper-dark.png"><img src="docs/screenshots/ja-JP/skin-warm-paper-dark.png" alt="ウォームペーパーのダークテーマを適用した FilesMate" width="340"></a> |

… その他のテーマや色のカスタマイズは **設定 → 外観** にあります。

## 閲覧と検索

<table>
<tr><th colspan="2" align="left">タブと分割ペイン</th></tr>
<tr><td colspan="2"><a href="docs/screenshots/ja-JP/split-panes.png"><img src="docs/screenshots/ja-JP/split-panes-wide.png" alt="2 つのフォルダーを左右に並べた FilesMate" width="702"></a></td></tr>
<tr><td colspan="2">2 つのフォルダーを並べて閲覧し、タブを別のウィンドウへドラッグして移動できます。</td></tr>
<tr><th width="340" align="left">編集できるアドレスバー</th><th width="340" align="left">ファイルの全体検索</th></tr>
<tr><td width="340"><a href="docs/screenshots/ja-JP/address-bar.png"><img src="docs/screenshots/ja-JP/address-bar.png" alt="アドレスバーで編集するパス全体を選択した状態" width="340"></a></td><td width="340"><a href="docs/screenshots/ja-JP/global-search.png"><img src="docs/screenshots/ja-JP/global-search.png" alt="全体検索に表示されたファイル名の検索結果" width="340"></a></td></tr>
<tr><td width="340"><kbd>Ctrl+L</kbd> でパスを編集し、開きたい場所を入力または貼り付けます。</td><td width="340"><kbd>Alt+Space</kbd> で索引済みのファイル名を検索します。検索結果ページでは文書の本文も検索できます。</td></tr>
</table>

## 作業環境のカスタマイズ

| 右クリックメニューの編集 | ツールバーのカスタマイズ |
| :--- | :--- |
| <a href="docs/screenshots/ja-JP/context-menu-editor.png"><img src="docs/screenshots/ja-JP/context-menu-editor.png" alt="コマンドとサブメニューを表示する右クリックメニューの編集画面" width="340"></a> | <a href="docs/screenshots/ja-JP/toolbar-layout.png"><img src="docs/screenshots/ja-JP/toolbar-layout.png" alt="プレビューとコマンドグループを表示するツールバーの編集画面" width="340"></a> |
| コマンドの順序や表示を変更し、サブメニューを整理できます。 | グループの並びやボタンの名前を変えながら、仕上がりを確認できます。 |
| **ブックマーク** | **タグとアイコン** |
| <a href="docs/screenshots/ja-JP/bookmarks.png"><img src="docs/screenshots/ja-JP/bookmarks.png" alt="設定画面に表示されたブックマークのグループ" width="340"></a> | <a href="docs/screenshots/ja-JP/tag-icons.png"><img src="docs/screenshots/ja-JP/tag-icons.png" alt="Kubai アイコンが並ぶタグのアイコン選択画面" width="340"></a> |
| よく使うフォルダーをグループ化して、ブックマークバーに追加できます。 | タグを種類別に整理し、各種類に Kubai のラインアイコンを設定できます。 |

## ファイル操作

| クイックプレビュー | 一括名前変更 |
| :--- | :--- |
| <a href="docs/screenshots/ja-JP/quick-preview.png"><img src="docs/screenshots/ja-JP/quick-preview.png" alt="アウトラインと Markdown 文書のプレビュー" width="340"></a> | <a href="docs/screenshots/ja-JP/batch-rename.png"><img src="docs/screenshots/ja-JP/batch-rename.png" alt="変更前のファイル名と連番を付けた変更案の一覧" width="340"></a> |
| **Space** キーで対応する文書、画像、音声をプレビューできます。 | 連番や命名ルールを適用した結果を確認してから、選択したファイルの名前を変更できます。 |
| **使用中のプロセス** | **フォルダーツリー** |
| <a href="docs/screenshots/ja-JP/lock-owners.png"><img src="docs/screenshots/ja-JP/lock-owners.png" alt="使用中のプロセスと開いているファイルの一覧" width="340"></a> | <a href="docs/screenshots/ja-JP/tree-view.png"><img src="docs/screenshots/ja-JP/tree-view.png" alt="階層をガイド線でつないだフォルダーツリー" width="340"></a> |
| ファイルやフォルダーを使用中のプロセスを確認し、ロックの解除を要求できます。 | 一覧の中でフォルダーを展開できます。階層をつなぐガイド線の表示は設定で切り替えられます。 |

## ダウンロードとビルド

対応環境は **Windows 11 x64** です。

- **インストーラー版** · リリースに添付された Windows x64 の `.exe` を実行します。
- **ポータブル版** · `*-Portable-x64.zip` を書き込み可能なフォルダーに展開し、`filesmate-rust.exe` を開きます。設定と検索インデックスは、同じ場所にある `FilesMateData` フォルダーに保存されます。

[最新版をダウンロード](https://github.com/DieDust/FilesMate/releases/latest) · [ソースからビルド（英語）](docs/build.md) · [リリースノート（英語・簡体字中国語）](release-notes/0.1.0-test-beta.20261203.polish279.md)

## 謝辞

タグのアイコン選択には 1,285 点の Kubai ラインアイコンを収録しています。各 SVG のソースと MIT ライセンスをリポジトリに同梱しています。

[アイコンのソースとライセンス（英語）](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [サードパーティーの通知（英語）](THIRD-PARTY-NOTICES.md) · [開発に参加（英語）](CONTRIBUTING.md) · [問題を報告](https://github.com/DieDust/FilesMate/issues)
