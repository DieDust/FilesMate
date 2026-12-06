# FilesMate

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · **日本語**

FilesMate は Windows 11 x64 向けのオープンソースのファイルマネージャーです。Rust で開発し、GPU アクセラレーションに対応する GPUI で画面を描画します。

## 分割ペインとフォルダータブ

**設定 → 全般 → ウィンドウとタブ** で **高度なタブ機能** をオンにすると、分割ペインごとに独立したフォルダータブを使えます。固定したタブは各ペインの先頭に並び、ペインを開き直すと元のペインに戻ります。固定タブから別のフォルダーを開くと、新しいタブに表示されます。

<a href="docs/screenshots/ja-JP/advanced-tabs.png"><img src="docs/screenshots/ja-JP/advanced-tabs.png" alt="左右のペインに独立したフォルダータブがあり、固定タブが先頭に並んでいる画面" width="702"></a>

ペイン内のタブバーの空白をダブルクリックすると、表示中のフォルダータブを複製できます。<kbd>Ctrl</kbd> を押しながら普段どおりにフォルダーを開くと、新しいタブが使われます。通常のタブは別のウィンドウへドラッグして移動できます。

## 全体検索とランチャー

ファイル名、文書の本文、またはその両方を検索できます。全体検索では、対応する文書の抜粋に一致箇所が強調表示されます。ファイルマネージャーとランチャーは NTFS のファイル名インデックスとローカルの本文インデックスを共有しています。検索語を変えたときや再起動後も、登録済みの本文を再利用できます。

<a href="docs/screenshots/ja-JP/global-search.png"><img src="docs/screenshots/ja-JP/global-search.png" alt="ファイル名の一致と強調表示された本文の抜粋が並ぶ全体検索の結果" width="702"></a>

<kbd>Alt+Space</kbd> でランチャーを開き、ファイル、文書の本文、インストール済みのアプリを検索できます。<kbd>Enter</kbd> で選択中の結果を開きます。未選択の場合は先頭の結果を開きます。対応するファイルは <kbd>Space</kbd> でプレビューできます。

<a href="docs/screenshots/ja-JP/launcher-search.png"><img src="docs/screenshots/ja-JP/launcher-search.png" alt="検索結果と Space キーでプレビューする案内が表示されたランチャー" width="480"></a>

## メニュー・ブックマーク・設定

| 右クリックメニューの編集 | タブバーの右クリックメニュー |
| :--- | :--- |
| <a href="docs/screenshots/ja-JP/context-menu-editor.png"><img src="docs/screenshots/ja-JP/context-menu-editor.png" alt="コマンドとサブメニューを表示する右クリックメニューの編集画面" width="340"></a> | <a href="docs/screenshots/ja-JP/tab-context-menu.png"><img src="docs/screenshots/ja-JP/tab-context-menu.png" alt="上部のタブバーに表示されたタブとウィンドウの操作メニュー" width="340"></a> |
| コマンドの順序や表示を変更し、サブメニューを整理できます。 | タブを右クリックすると固定できます。**+** の右側でもメニューを開けます。タブとウィンドウの操作が分かれており、5 分以上使用していない未固定のタブをまとめて閉じられます。 |
| **ブックマーク** | **全般設定と設定検索** |
| <a href="docs/screenshots/ja-JP/bookmarks.png"><img src="docs/screenshots/ja-JP/bookmarks.png" alt="グループが左揃えで、入れ子のフォルダーが表示されたブックマーク設定" width="340"></a> | <a href="docs/screenshots/ja-JP/settings-general.png"><img src="docs/screenshots/ja-JP/settings-general.png" alt="起動時の選択肢とホームのスイッチが揃った全般設定" width="340"></a> |
| ブックマークを階層で整理し、よく使う場所をブックマークバーへ追加できます。ブックマークと閲覧履歴ではドラッグで範囲選択でき、<kbd>Alt+A</kbd> で絞り込み後の項目をすべて選べます。 | 起動とホームの設定項目が揃って表示されます。設定検索では該当項目のカテゴリが分かり、結果を選ぶとその項目に移動します。 |

- グループの並びやボタン名を変えながら、ツールバーの仕上がりを確認できます。[ツールバーの配置](docs/screenshots/ja-JP/toolbar-layout.png)
- タグを種類別に整理し、各種類に Kubai のラインアイコンを設定できます。[タグとアイコン](docs/screenshots/ja-JP/tag-icons.png)
- <kbd>Ctrl+L</kbd> でパス全体を編集し、開きたい場所を入力または貼り付けます。[アドレスバー](docs/screenshots/ja-JP/address-bar.png)

## テーマ

| ミストブルー · ライト | ウォームペーパー · ライト |
| :--- | :--- |
| <a href="docs/screenshots/ja-JP/skin-mist-blue-light.png"><img src="docs/screenshots/ja-JP/skin-mist-blue-light.png" alt="ミストブルーのライトテーマを適用した FilesMate" width="340"></a> | <a href="docs/screenshots/ja-JP/skin-warm-paper-light.png"><img src="docs/screenshots/ja-JP/skin-warm-paper-light.png" alt="ウォームペーパーのライトテーマを適用した FilesMate" width="340"></a> |
| **ミストブルー · ダーク** | **ウォームペーパー · ダーク** |
| <a href="docs/screenshots/ja-JP/skin-mist-blue-dark.png"><img src="docs/screenshots/ja-JP/skin-mist-blue-dark.png" alt="ミストブルーのダークテーマを適用した FilesMate" width="340"></a> | <a href="docs/screenshots/ja-JP/skin-warm-paper-dark.png"><img src="docs/screenshots/ja-JP/skin-warm-paper-dark.png" alt="ウォームペーパーのダークテーマを適用した FilesMate" width="340"></a> |

… その他のテーマや色のカスタマイズは **設定 → 外観** にあります。

## ファイル操作

| クイックプレビュー | 一括名前変更 |
| :--- | :--- |
| <a href="docs/screenshots/ja-JP/quick-preview.png"><img src="docs/screenshots/ja-JP/quick-preview.png" alt="アウトラインと Markdown 文書のプレビュー" width="340"></a> | <a href="docs/screenshots/ja-JP/batch-rename.png"><img src="docs/screenshots/ja-JP/batch-rename.png" alt="変更前のファイル名と連番を付けた変更案の一覧" width="340"></a> |
| **Space** キーで対応する文書、画像、音声をプレビューできます。 | 連番や命名ルールを適用した結果を確認してから、選択したファイルの名前を変更できます。 |
| **使用中のプロセス** | **フォルダーツリー** |
| <a href="docs/screenshots/ja-JP/lock-owners.png"><img src="docs/screenshots/ja-JP/lock-owners.png" alt="使用中のプロセスと開いているファイルの一覧" width="340"></a> | <a href="docs/screenshots/ja-JP/tree-view.png"><img src="docs/screenshots/ja-JP/tree-view.png" alt="階層をガイド線でつないだフォルダーツリー" width="340"></a> |
| ファイルやフォルダーを使用中のプロセスを確認し、ロックの解除を要求できます。 | 一覧の中でフォルダーを展開できます。階層をつなぐガイド線の表示は設定で切り替えられます。 |

一括操作で同じ名前の項目を個別に確認し、新旧の内容を左右に並べて比較できます。操作履歴では項目ごとの結果を確認でき、対応する置き換え操作を元に戻せます。

<a href="docs/screenshots/ja-JP/file-conflicts.png"><img src="docs/screenshots/ja-JP/file-conflicts.png" alt="同名項目の一覧と新旧テキストの左右比較" width="600"></a>

## ダウンロードとビルド

対応環境は **Windows 11 x64** です。

- **インストーラー版** · リリースに添付された Windows x64 の `.exe` を実行します。
- **ポータブル版** · `*-Portable-x64.zip` を書き込み可能なフォルダーに展開し、`filesmate-rust.exe` を開きます。設定と検索インデックスは、同じ場所にある `FilesMateData` フォルダーに保存されます。

[最新版をダウンロード](https://github.com/DieDust/FilesMate/releases/latest) · [ソースからビルド（英語）](docs/build.md) · [リリースノート](release-notes/0.1.0-test-beta.20261206.polish314.md#日本語)

## 謝辞

タグのアイコン選択には 1,285 点の Kubai ラインアイコンを収録しています。各 SVG のソースと MIT ライセンスをリポジトリに同梱しています。

[アイコンのソースとライセンス（英語）](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [サードパーティーの通知（英語）](THIRD-PARTY-NOTICES.md) · [開発に参加（英語）](CONTRIBUTING.md) · [問題を報告](https://github.com/DieDust/FilesMate/issues)
