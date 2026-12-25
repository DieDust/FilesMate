<h1 align="center"><img src="crates/desktop/assets/brand-c.svg" width="34" alt=""> FilesMate</h1>

<p align="center"><a href="README.md">English</a> · <a href="README.zh-CN.md">简体中文</a> · <a href="README.zh-TW.md">繁體中文</a> · <strong>日本語</strong></p>

<p align="center">Rust で開発した Windows 11 x64 向けのオープンソースファイルマネージャー</p>

<p align="center">
  <strong><a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261225.polish443/FilesMate-Rust-Polish443-Upgrade-x64.exe">インストーラー</a></strong> ·
  <a href="https://github.com/DieDust/FilesMate/releases/download/v0.1.0-test-beta.20261225.polish443/FilesMate-Polish443-Portable-x64.zip">ZIP 版</a> ·
  <a href="release-notes/0.1.0-test-beta.20261225.polish443.md#日本語">更新履歴</a> ·
  <a href="https://github.com/DieDust/FilesMate/releases">全リリース</a> ·
  <a href="#ダウンロードとビルド">ビルド手順</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/ja-JP/advanced-tabs-dark.png">
  <img src="docs/screenshots/ja-JP/advanced-tabs.png" width="100%" alt="ミストブルーの左右のペインに「企画」と「資料室」を固定し、サイドバーに WebDAV と SFTP のサーバーを表示した画面">
</picture>

<table align="center">
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#分割ペインとフォルダータブ">分割とタブ</a></strong><br>最大 4 ペインでタブを管理</td>
    <td width="33%" align="center" valign="top"><strong><a href="#全体検索とランチャー">検索と起動</a></strong><br>ランチャーで本文やアプリを検索</td>
    <td width="33%" align="center" valign="top"><strong><a href="#ファイル操作">ファイル操作</a></strong><br>プレビューと名前の一括変更</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#ファイル転送">ファイル転送</a></strong><br>LAN 転送とスマホの QR 共有</td>
    <td width="33%" align="center" valign="top"><strong><a href="#コレクションとリモート転送">収集と転送</a></strong><br>ファイルの収集と SFTP 接続</td>
    <td width="33%" align="center" valign="top"><strong><a href="#同名ファイルの比較と取り消し">同名ファイル</a></strong><br>差分表示と置き換えの取り消し</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#メニューとブックマークとタグ">メニューとタグ</a></strong><br>ツールバーの編集と色分け</td>
    <td width="33%" align="center" valign="top"><strong><a href="#テーマ">テーマ</a></strong><br>6 種類のテーマとライト・ダーク表示</td>
    <td width="33%" align="center" valign="top"><strong><a href="#設定と移行">設定の移行</a></strong><br>設定とタブを新しい PC に移行</td>
  </tr>
  <tr>
    <td width="33%" align="center" valign="top"><strong><a href="#space-analysis">ディスク使用量の分析</a></strong><br>フォルダー・種類・大きいファイル別に確認</td>
    <td width="33%" align="center" valign="top"><strong><a href="#ai-clients">MCP 連携</a></strong><br>外部クライアントにファイル操作を提供</td>
    <td width="33%" align="center" valign="top"><strong><a href="#git-workspace">Git ワークスペース</a></strong><br>差分の確認、ステージング、ブランチの切り替え</td>
  </tr>
</table>

## 分割ペインとフォルダータブ

右側に資料を開いたまま、左側で作業中のフォルダーを切り替えられます。**設定 → 全般 → ウィンドウとタブ** で **高度なタブ機能** を有効にすると、2～4 分割でペインごとにタブを使えます。上部のタブとペイン内のタブには個別に名前を付けられ、セッションの復元時に名前も戻ります。

- **固定と新規タブ**　固定したタブは各ペインの先頭に並び、ペインを開き直すと元の位置に戻ります。固定タブから別のフォルダーを開くか、<kbd>Ctrl</kbd> を押しながらフォルダーを開くと、新しいタブに表示されます。
- **複製と移動**　ペインのタブバーの空白をダブルクリックすると、表示中のフォルダータブを複製できます。通常のタブは別のペインやウィンドウにドラッグできます。ドラッグ中にタブの上で少し待つと、そのタブに切り替わります。
- **切り替えと復元**　<kbd>Ctrl+1</kbd> ～ <kbd>Ctrl+8</kbd> で先頭から 8 番目までのタブに、<kbd>Ctrl+9</kbd> で最後のタブに移動します。ホームの「最近使用したタブ」と「最近閉じたタブ」は個別に表示でき、閉じたタブを選ぶと開き直せます。

上部のタブでフォルダー名をクリックすると、ペインが切り替わります。タブ名の文字数は各ペインに均等に割り当てられます。0 にすると自動調整されます。 [3 分割の画面を見る](docs/screenshots/ja-JP/split-panes-wide.png)

<a href="docs/screenshots/ja-JP/split-panes.png"><img src="docs/screenshots/ja-JP/split-panes.png" alt="4 つのペインを 1 つのタブにまとめ、操作中の「調査」を青色で表示" width="100%"></a>

<table>
<tr>
  <th width="50%">タブバーの右クリックメニュー</th>
  <th width="50%">アドレスバーと移動</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/tab-context-menu.png"><img src="docs/screenshots/ja-JP/tab-context-menu-detail.png" alt="上部のタブバーに表示されたタブとウィンドウの操作メニュー" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/address-bar.png"><img src="docs/screenshots/ja-JP/address-bar-detail.png" alt="アドレスバーと移動" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

タブを右クリックして固定、名前の変更、既定名への復元ができます。プラスボタンの右側ではタブとウィンドウの操作が分かれており、5 分以上使っていない未固定のタブをまとめて閉じられます。

</td>
<td valign="top">

<kbd>Ctrl+L</kbd> でパス全体を編集したり、移動先を貼り付けたりできます。マウスのサイドボタンで現在のペインの履歴を前後に移動できます。一覧の空白をダブルクリックして上の階層に戻る設定もあります。

アドレスバーの上位フォルダーにファイルをドラッグすると、同じボリュームでは移動し、別のボリュームではコピーします。<kbd>Ctrl</kbd> を押しながらドラッグするとコピー、<kbd>Shift</kbd> なら移動になります。切り取った項目は薄く表示され、<kbd>Esc</kbd> で切り取りを取り消せます。

</td>
</tr>
</table>

## 全体検索とランチャー

ファイル名を忘れても、覚えている一文から探せます。ファイル名、文書の本文、またはその両方を検索すると、対応する文書の抜粋に一致箇所が強調表示されます。

<a href="docs/screenshots/ja-JP/global-search.png"><img src="docs/screenshots/ja-JP/global-search.png" alt="ファイル名の一致と強調表示された本文の抜粋が並ぶ全体検索の結果" width="100%"></a>

**検索結果の絞り込み**　フォルダー内検索と全体検索で「フィルター → 拡張子」を開き、`png pdf` と入力して必要な形式をクリックします。複数選択でき、選んだ形式はメニューに表示されます。**×** でキーワードだけを消せます。「フィルターを解除」を押すとキーワードが残ります。

**ウィンドウの切り替え**　全体検索でファイル名の検索が完了した後、別のウィンドウやタブに切り替えると結果一覧の自動更新を一時停止します。インデックスの更新は続き、戻ったときに変更がまとめて反映されます。

**ローカルドライブと NAS**　ファイルマネージャーとランチャーは NTFS のファイル名インデックスとローカルの本文インデックスを共有します。検索語を変えた場合や再起動後も登録済みの本文を再利用できます。SMB 共有やネットワークドライブがオフラインでも登録済みのファイル名を検索でき、開くときに実際のパスを確認します。

**ランチャー**　<kbd>Alt+Space</kbd> でファイル、文書の本文、インストール済みのアプリを検索できます。<kbd>Enter</kbd> で選択中の結果を開き、<kbd>Space</kbd> で対応するファイルをプレビューします。未選択なら先頭の結果が対象です。

<p align="center"><a href="docs/screenshots/ja-JP/launcher-search.png"><img src="docs/screenshots/ja-JP/launcher-search.png" alt="検索結果と Space キーでプレビューする案内が表示されたランチャー" width="100%"></a></p>

<table>
<tr>
  <th width="50%">コマンドパレット</th>
  <th width="50%">よく使うフォルダーへ移動</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/command-palette.png"><img src="docs/screenshots/ja-JP/command-palette-detail.png" alt="コマンドパレット" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/quick-jump.png"><img src="docs/screenshots/ja-JP/quick-jump-detail.png" alt="よく使うフォルダーへ移動" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

<kbd>Ctrl+K</kbd> で操作名を入力します。現在のフォルダーでターミナルを開く、フルパスをコピーする、ペインを分割する、チェックサムを計算するといった操作を呼び出せます。

</td>
<td valign="top">

<kbd>Ctrl+J</kbd> でフォルダーを検索します。`#タグ名` や `@ブックマーク名` で絞り込み、<kbd>Enter</kbd> で移動、<kbd>Ctrl+Enter</kbd> で新しいタブに開きます。

</td>
</tr>
</table>

<a id="space-analysis"></a>

## ディスク使用量の分析

ドライブやフォルダーを右クリックし、**ディスク使用量の分析** を選びます。面積は使用量を表し、拡張子ごとに色が分かれます。見出しで階層をたどり、マウスを合わせるとフルパスを確認できます。ダブルクリックや設定した操作でフォルダーを開き、「戻る」「進む」「上へ」で移動できます。

- **大きなファイルを探す**　種類別に比較し、大きいファイルの一覧で場所を確認できます。<kbd>Ctrl+F</kbd> で再スキャンせずに絞り込めます。凡例の拡張子をクリックすると、該当するファイルが表示されます。「戻る」で元の図に戻れます。
- **容量を比較する**　一覧を広げるとファイル数とフォルダー数が表示されます。対応するボリュームではサイズとディスク上のサイズを比較できます。その他の使用領域には、ファイルシステムのメタデータなどツリーに含まれない領域が含まれます。
- **並べて整理する**　分析タブを分割ペインにドラッグし、移動先と並べて表示できます。新しい NTFS サービスはドライブ全体の分析に MFT を利用します。通常のフォルダーは並列でスキャンし、<kbd>Esc</kbd> で中止できます。

[![フォルダー階層、使用量、拡張子による色分け](docs/screenshots/ja-JP/space-analysis.png)](docs/screenshots/ja-JP/space-analysis.png)

## ファイル転送

**設定 → デバイスと転送** で「クロスデバイス転送を有効にする」をオンにし、**転送ウィンドウを開く** を選びます。ウィンドウを最前面に固定すると、複数のフォルダーからファイルをドラッグできます。

<table>
<tr>
  <th width="50%">LAN 内で送信</th>
  <th width="50%">スマートフォンと共有</th>
</tr>
<tr>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/ja-JP/quick-transfer.png"><img src="docs/screenshots/ja-JP/quick-transfer.png" alt="FilesMate と LocalSend のデバイス一覧から Studio を選び、旅行用のファイル 3 件を送信する画面" width="100%"></a></td>
  <td width="50%" align="center" valign="top"><a href="docs/screenshots/ja-JP/qr-transfer.png"><img src="docs/screenshots/ja-JP/qr-transfer.png" alt="ダウンロード用のファイル 2 件とスマートフォンから届いた集合時刻を表示する QR タブ。コードは表示例です。" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

FilesMate または LocalSend のデバイスを 1 台以上選び、ファイルやフォルダーをドロップします。「毎回確認」にすると、一覧と送信先を確認してから「今すぐ送信」を押せます。

</td>
<td valign="top">

同じネットワークに接続したスマートフォンで、転送ウィンドウの QR コードを読み取ります。アプリを入れずに、ブラウザーで写真のアップロード、ファイルのダウンロード、テキストやリンクの送受信ができます。

</td>
</tr>
</table>

ファイル一覧から QR 共有をやり直すと、前回のファイルが今回の選択内容に入れ替わります。追加するには、QR ウィンドウの追加ボタンを使うか、ファイルを直接ドラッグします。PC でファイルを追加すると、スマートフォンのページに自動で反映されます。QR コードを読み取り直す必要はありません。進捗は転送カードで、結果は **操作履歴** で確認できます。ファイルが多い場合は、スマートフォンでページをめくったり、ページ番号を指定したりできます。共有中の全ファイルを ZIP でまとめてダウンロードすることもできます。

## テーマ

<table>
<tr>
  <th width="50%">ミストブルー</th>
  <th width="50%">生成り</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/advanced-tabs.png"><img src="docs/screenshots/ja-JP/skin-mist-blue-detail.png" alt="FilesMate · ミストブルー · ライト" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/skin-warm-paper-light.png"><img src="docs/screenshots/ja-JP/skin-warm-paper-detail.png" alt="FilesMate · 生成り · ライト" width="100%"></a></td>
</tr>
<tr>
  <th width="50%">グレー</th>
  <th width="50%">Windows 11</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/skin-gray-light.png"><img src="docs/screenshots/ja-JP/skin-gray-detail.png" alt="FilesMate · グレー · ライト" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/skin-explorer-light.png"><img src="docs/screenshots/ja-JP/skin-explorer-detail.png" alt="FilesMate · Windows 11 · ライト" width="100%"></a></td>
</tr>
</table>

**設定 → 外観** でテーマを切り替えられます。Windows 11 のアイコンは既定でシステム仕様になり、個別に変更できます。 [Windows 11 のダークモードを見る](docs/screenshots/ja-JP/skin-explorer-dark.png)

## ファイル操作

**クイックプレビュー**

<kbd>Space</kbd> で文書、画像、音声、動画をプレビューします。Markdown は見出しから、PDF はサムネイルから移動できます。<kbd>Alt+P</kbd> で右側のプレビューを開きます。

<a href="docs/screenshots/ja-JP/quick-preview.png"><img src="docs/screenshots/ja-JP/quick-preview.png" alt="アウトラインと Markdown 文書のプレビュー" width="100%"></a>

**一括名前変更**

連番や命名ルールを設定し、元のファイル名と変更案を比較してから、選択したファイルに適用できます。

<a href="docs/screenshots/ja-JP/batch-rename.png"><img src="docs/screenshots/ja-JP/batch-rename.png" alt="変更前のファイル名と連番を付けた変更案の一覧" width="100%"></a>

<table>
<tr>
  <th width="50%">使用中のプロセス</th>
  <th width="50%">フォルダーツリー</th>
</tr>
<tr>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/lock-owners.png"><img src="docs/screenshots/ja-JP/lock-owners.png" alt="使用中のプロセスと開いているファイルの一覧" width="100%"></a></td>
  <td width="50%" valign="top"><a href="docs/screenshots/ja-JP/tree-view.png"><img src="docs/screenshots/ja-JP/tree-view.png" alt="階層をガイド線でつないだフォルダーツリー" width="100%"></a></td>
</tr>
<tr>
<td valign="top">

移動や削除ができないときに、ファイルやフォルダーを使用中のプロセスを確認できます。項目を展開してパスを確認し、ロックの解除を要求できます。

</td>
<td valign="top">

現在の一覧でフォルダーを順に展開できます。階層をつなぐガイド線の表示は設定で切り替えられます。

</td>
</tr>
</table>

- **画像とメディア**　ホイールで同じフォルダーの画像だけを順に表示します。<kbd>Ctrl</kbd> を押しながら回すと拡大・縮小できます。音声と動画では同じフォルダーのプレイリストを利用できます。
- **アーカイブ**　クイックプレビューで ZIP の中身を確認し、展開先を選べます。
- **ファイルの検証**　MD5、SHA-1、SHA-256、SHA-512 を計算し、配布元が提供する値を貼り付けて照合できます。

### 同名ファイルの比較と取り消し

一括コピーで同名のファイルが見つかったら、項目ごとに新旧のテキストを左右に並べ、スキップ、置き換え、両方を残す操作を選べます。同じフォルダーにコピーすると連番付きの複製が作成されます。

<p align="center"><a href="docs/screenshots/ja-JP/file-conflicts.png"><img src="docs/screenshots/ja-JP/file-conflicts.png" alt="同名項目の一覧と新旧テキストの左右比較" width="100%"></a></p>

操作履歴には項目ごとの結果が残り、対応する置き換え操作を取り消せます。終了時に次回のために保存したタブは、手動で閉じたタブとして記録されません。

## コレクションとリモート転送

**コレクション**

複数のフォルダーからファイルをドラッグするか、選択中の項目を追加します。目的のフォルダーで全選択してまとめてコピーや移動ができます。ダブルクリックで開き、コレクションから外しても元のファイルは残ります。

<a href="docs/screenshots/ja-JP/collection.png"><img src="docs/screenshots/ja-JP/collection.png" alt="企画と資料室からファイルを 3 件集めたコレクション" width="100%"></a>

**リモートドロワー**

ホームやフォルダーからリモートペインを開き、接続したデバイス、WebDAV、SFTP とローカルを並べて閲覧できます。幅を狭めると種類、サイズ、日付がファイル名の下に移ります。

リモートのアドレスバーにファイルのフルパスを貼り付けて Enter キーを押すと、現在のローカルフォルダーにダウンロードできます。フォルダーのパスならそのまま開きます。

<a href="docs/screenshots/ja-JP/remote-drawer.png"><img src="docs/screenshots/ja-JP/remote-drawer.png" alt="ローカルと WebDAV のフォルダーを並べてリモートのアドレスバーを右クリックした画面" width="100%"></a>

- **ドロップ先**　強調表示されたフォルダーにドロップするとその中に、一覧の空白にドロップすると現在のフォルダーに保存されます。
- **デバイスやサーバーの追加**　転送ウィンドウの **＋** から固定 IP アドレス、WebDAV または SFTP サーバーを追加できます。接続後はリモートペインでファイルを閲覧、転送できます。アップロード時はフォルダー構成が維持されます。同名のファイルがある場合は、新しいファイルに `報告書 (2).pdf` のように連番が付き、元のファイルも残ります。
- **リモートパス**　アドレスバーを右クリックすると、パスのコピーや編集、「貼り付けて移動」ができます。長いパスの途中が省略されていても、コピーすると全体を取得できます。

## メニューとブックマークとタグ

右クリックメニューには、Windows の拡張機能が提供するアイコンが表示されます。アイコンがない場合は FilesMate の標準アイコンが使われます。

<a href="docs/screenshots/ja-JP/menu-details.png"><img src="docs/screenshots/ja-JP/menu-details.png" alt="サイドバーのショートカット、ファイルの右クリックメニュー、サムネイルの表示設定、通知領域のメニュー" width="100%"></a>

**右クリックメニューの編集**

コマンドの順序や表示を変え、サブメニューを整理できます。拡張機能のコマンドは Windows の完全な右クリックメニューから呼び出せます。

<a href="docs/screenshots/ja-JP/context-menu-editor.png"><img src="docs/screenshots/ja-JP/context-menu-editor.png" alt="コマンドとサブメニューを表示する右クリックメニューの編集画面" width="100%"></a>

**ツールバーの配置**

グループやボタンを並べ替え、新規作成、並べ替え、表示などの位置を調整できます。ボタン名の変更はその場で確認できます。

<a href="docs/screenshots/ja-JP/toolbar-layout.png"><img src="docs/screenshots/ja-JP/toolbar-layout.png" alt="ツールバーの配置" width="100%"></a>

**ブックマークと閲覧履歴**

階層ごとに整理して、よく使う場所をブックマークバーに追加できます。ブックマークや閲覧履歴でドラッグして範囲選択するか、<kbd>Alt+A</kbd> で絞り込み後の項目をすべて選べます。

<a href="docs/screenshots/ja-JP/bookmarks.png"><img src="docs/screenshots/ja-JP/bookmarks.png" alt="グループが左揃えで、入れ子のフォルダーが表示されたブックマーク設定" width="100%"></a>

**タグとアイコン**

ファイルのタグを色や種類で整理し、種類ごとに Kubai のラインアイコンを割り当てて、サイドバーで見分けやすくできます。

<a href="docs/screenshots/ja-JP/tag-icons.png"><img src="docs/screenshots/ja-JP/tag-icons.png" alt="タグとアイコン" width="100%"></a>

<a id="ai-clients"></a>

## MCP 連携

FilesMate に AI は内蔵されていません。必要な場合のみ、選択した外部 AI クライアントに MCP を通じてローカルのファイル操作を提供できます。

**設定 → MCP 連携** でクライアントを選び、接続を確定します。クライアントを再起動して必要な権限を確認し、そのクライアントで依頼してください。ツールを呼び出すかどうかはクライアントとモデルが判断します。

ツール一覧を取得するために、セッションの開始時に `filesmate-rust.exe --mcp` を起動するクライアントがあります。ツールの一覧を取得してもディスクはスキャンされません。最初のツール呼び出しまたはリソースの読み込み時にインストール済みの実行ファイルを検証します。同じ接続では検証結果を再利用し、待機中はリクエストを待つだけです。更新中は対象の MCP 接続が切断されます。自動で再接続されない場合は、手動で接続し直すかクライアントを再起動してください。

**Skill の更新**　上書きアップグレード後に初めて FilesMate を起動すると、このインストールで管理中のクライアントにある未編集の Skill が元の言語で更新されます。編集済みの内容や解除した接続は変更しません。クライアントを再起動すると反映されます。

- **検索と分析**　「ドキュメントから期末試験のファイルを探して」「ダウンロードで中身が同じファイルを探して」と依頼できます。本文検索やフォルダーツリーの表示、容量分析、SHA-256 による重複確認、ファイルロックの確認に対応します。
- **条件を組み合わせて検索**　「ダウンロードとドキュメントから歴史の過去問を探し、模擬試験を除いてフォルダー別に集計して」と頼めます。名前の検索では既存のインデックスを優先します。対象外のファイルを確認するときは `use_index:false` を使います。簡易ツリーでは階層とバイト数を保ち、抜粋を明示します。
- **本文検索**　対象を絞って UTF-8 テキスト、DOCX、XLSX、PPTX、PDF の本文やしおりを検索できます。結果には抜粋と取得できた PDF のページ番号が付きます。スキャン文書には Windows のローカル OCR を選択できます。抽出できなかったファイルはスキップ件数に含まれます。
- **容量の分析**　一度のスキャンで整理候補も取得できます。検索結果と容量分析の保持時間はサイズに応じて 30、60、120 秒です。推定メモリ使用量と残り時間を確認でき、作業後は `release_snapshot` で解放できます。メモリ不足時には早めに解放されます。
- **ウィンドウ連携**　連携を許可すると、開いているタブの確認、ファイルの場所の表示、プレビューができます。タグ、コレクション、ごみ箱も確認できます。
- **タグ検索**　「復習タグの付いたファイルを探して」と頼んでみましょう。`tags_manage` はページ単位で結果を取得できます。ローカルのコピーや移動のプレビューでリモート端末にファイルを送ることはできません。
- **クライアント別の権限**　「設定 → MCP 連携 → 権限」で「読み取り専用」または「読み書き」を選びます。フォルダーの作成、コピー、移動、名前の変更は個別に自動化できます。フォルダーを指定しない場合、クライアントがアクセスできるローカルドライブ全体が対象です。指定した場合は、操作元と操作先の両方がその範囲内にあるときだけ自動で実行されます。上書きと復元には毎回確認が必要です。
- **リクエストの一括確認**　複数のリクエストを、サイズを変更できる一つのウィンドウにまとめて表示します。接続中は後からでも項目ごとに確認できます。進捗を調べるときは元のジョブ ID で結果を取得できるので、再送する必要はありません。
- **ごみ箱への移動**　削除は既定でオフです。整理候補をプレビューし、必要に応じて対象クライアントの「ごみ箱への移動リクエストを許可」をオンにします。FilesMate でパスを確認し、残す項目のチェックを外します。自動操作を有効にしても毎回確認が必要です。結果と元に戻せる操作は操作履歴で確認できます。手動設定の `--read-only` では変更できません。`--allowed-root` で対象範囲を制限できます。

**検出対象のクライアント**　Codex · Claude Code · Cursor · Gemini CLI · Antigravity · OpenCode · WorkBuddy · GitHub Copilot · Kivio · DeepSeek Harness

連携前に Kivio を終了してください。連携後に再起動し、必要に応じて Kivio 側でツールを有効にしてください。 DeepSeek Harness の連携は、現在のユーザーの全プロファイルに適用されます。

[![外部クライアントと権限設定](docs/screenshots/ja-JP/ai-clients.png)](docs/screenshots/ja-JP/ai-clients.png)

<a id="git-workspace"></a>

## Git ワークスペース

Git をインストールし、**設定 → 全般** で **Git 連携を有効にする** をオンにします。既定ではオフです。信頼できるリポジトリでのみ使用してください。アドレスバーの横にあるブランチ名をクリックすると、ステージ済み・未ステージのファイルと行単位の差分が表示されます。差分の下にあるボタンで、変更したファイルを前後に切り替えられます。

ファイルごとにステージまたは解除し、メッセージを入力してコミットを確認できます。履歴の確認、ローカルブランチの作成と切り替えにも対応します。上流ブランチを設定すると、早送りでのプルとプッシュが可能です。

[![Git ワークスペースのステージングと差分](docs/screenshots/ja-JP/git-workspace.png)](docs/screenshots/ja-JP/git-workspace.png)

## 設定と移行

初回起動時に検索範囲を選ぶと、バックグラウンドでインデックスが作成されます。**設定 → 全般 → クイックセットアップ** から容量分析、MCP 連携、Git の図解ガイドをいつでも開けます。

<details>
<summary>クイックセットアップ · 便利な機能を試す</summary>

<a href="docs/screenshots/ja-JP/quick-setup.png"><img src="docs/screenshots/ja-JP/quick-setup.png" alt="クイックセットアップ" width="100%"></a>

</details>

**全般設定と設定検索**

起動時に開く場所、前回のセッションの復元、ホームの表示内容を設定できます。検索結果にはカテゴリが表示され、選択すると該当する設定に移動します。

<a href="docs/screenshots/ja-JP/settings-general.png"><img src="docs/screenshots/ja-JP/settings-general.png" alt="起動時の選択肢とホームのスイッチが揃った全般設定" width="100%"></a>

**設定のエクスポートとインポート**

**設定 → 診断と復旧 → 設定のインポートとエクスポート** から設定を書き出します。別の PC で設定、ブックマーク、ファイルタグ、分割ペイン、テーマ、履歴を復元できます。

<a href="docs/screenshots/ja-JP/diagnostics-backup.png"><img src="docs/screenshots/ja-JP/diagnostics-backup.png" alt="設定のエクスポートとインポート" width="100%"></a>

**システムのファイルダイアログ補助**　対応アプリでファイルを開くとき、名前を付けて保存するとき、フォルダーを選ぶときに FilesMate を使えます。アプリが指定した場所とファイルの種類を引き継ぎ、Windows のダイアログにも切り替えられます。

**インポート前のバックアップ**　現在の設定は読み込み前に自動でバックアップされます。ログイン情報、デバイスのペアリング、Windows のアクセス許可は PC ごとに管理されます。

## ダウンロードとビルド

対応環境は **Windows 11 x64** です。

- **インストーラー版** · リリースに添付された Windows x64 の `.exe` を実行します。
- **ポータブル版** · `*-Portable-x64.zip` を書き込み可能なフォルダーに展開し、`filesmate-rust.exe` を開きます。設定と検索インデックスは、同じ場所にある `FilesMateData` フォルダーに保存されます。

Rust で開発し、GPU アクセラレーション対応の GPUI で画面を描画します。

[最新版をダウンロード](https://github.com/DieDust/FilesMate/releases/latest) · [ソースからビルド（英語）](docs/build.md) · [リリースノート](release-notes/0.1.0-test-beta.20261225.polish443.md#日本語)

## 謝辞

タグのアイコン選択には 1,285 点の Kubai ラインアイコンを収録しています。各 SVG のソースと MIT ライセンスをリポジトリに同梱しています。

[アイコンのソースとライセンス（英語）](crates/desktop/assets/kubai-tag-icons/README.md)

[Apache-2.0](LICENSE) · [サードパーティーの通知（英語）](THIRD-PARTY-NOTICES.md) · [開発に参加（英語）](CONTRIBUTING.md) · [問題を報告](https://github.com/DieDust/FilesMate/issues)
