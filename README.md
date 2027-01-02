# WakeOnDisplay

[![GitHub stars](https://img.shields.io/github/stars/ryuya0124/WakeOnDisplay?style=flat-square&color=e0a500)](https://github.com/ryuya0124/WakeOnDisplay/stargazers)
[![GitHub release downloads](https://img.shields.io/github/downloads/ryuya0124/WakeOnDisplay/total?style=flat-square&color=007ec6)](https://github.com/ryuya0124/WakeOnDisplay/releases)
[![GitHub release](https://img.shields.io/github/v/release/ryuya0124/WakeOnDisplay?style=flat-square&color=2da44e)](https://github.com/ryuya0124/WakeOnDisplay/releases/latest)

PC本体が起動したまま画面だけが消えているとき、Wake-on-LAN（WoL）のマジックパケットを受け取って画面を点灯する常駐アプリです。本体のスリープ中や電源オフ時にはアプリは動作しません。画面ロックは解除しません。

## 特徴

- Windows 10/11（x64 / ARM64）とmacOS 13以降（Intel / Apple Silicon）に対応
- Electron、WebView、Node.jsを使わないRustネイティブ実装
- 自分のネットワークインターフェース宛の正しいマジックパケットだけに反応
- トレイまたはメニューバーだけのコンパクトなUI
- OS標準機能を使ったログイン時の自動起動
- WoL受信後に任意のユーザースクリプトを順番に実行

## インストール

[Releases](https://github.com/ryuya0124/WakeOnDisplay/releases) からOSに合う最新版をダウンロードしてください。

- Windows: `.exe` インストーラー
- macOS: Universal `.dmg`

起動するとWindowsではタスクトレイ、macOSではメニューバーにアイコンが表示され、UDPポート9で待受を開始します。

## 使い方

1. PC本体がスリープしないように設定し、画面の自動消灯を有効にします。
2. アプリを起動し、アイコンのメニューに「待受中（UDP 9）」と表示されることを確認します。受信許可を求められた場合は信頼できるネットワークで許可します。
3. 同じLAN内の送信機から、このPCのネットワークアダプターのMACアドレスを指定して、IPv4のUDPポート9へ送信します。Macでは `networksetup -listallhardwareports` の該当ポートのアドレスを使えます。

「WoL 受信済み」は宛先が一致したことを示します。画面の点灯を検出する表示ではありません。連続送信による重複を防ぐため、復帰処理から2秒未満の再受信は無視します。ポート使用中や受信エラー時は5秒ごとに待受を再試行します。

## トレイメニュー

- **自動起動**: ログイン時の自動起動を切り替えます。
- **スクリプトフォルダを開く**: WoL受信後に実行するスクリプトの保存先を開きます。
- **終了**: アプリを終了します。

設定ウィンドウはありません。すべての操作はトレイメニューで完結します。

## スクリプト実行

スクリプトフォルダ内のファイルを名前順に実行します。

- Windows: `.ps1`, `.bat`, `.cmd`
- macOS: `.sh`, `.applescript`, `.scpt`

WoLには送信者の認証がありません。信頼できるLANに受信を限定し、外部から実行されて困る処理は置かないでください。

- シンボリックリンクとフォルダ外のファイルは実行しません。
- rootまたは管理者権限で起動中はユーザースクリプトを実行しません。
- 各スクリプトは60秒でタイムアウトします。標準出力と標準エラーの記録は各16 KiBまでです。
- 多重実行を防ぎ、WoL受信後30秒間は再実行しません。

## ディスプレイ復帰方法

- Windows: PowerShellからCaps Lockを2回送信します。
- macOS: `caffeinate -u -t 20` を実行します。

## ログとデータ

ログ、スクリプト、ロックファイルはユーザーデータフォルダ内の `wakeondisplay` に保存されます。Electron版と同じ保存先なので既存のユーザースクリプトも引き継がれます。アンインストールしてもユーザースクリプトは自動削除しません。

[開発・ビルド手順](DEVELOPMENT.md)

## ライセンス

[MIT](LICENSE)

## 開発を応援する

このプロジェクトが役に立ったら、[GitHub Sponsors](https://github.com/sponsors/ryuya0124) で開発を応援していただけるとうれしいです。

[![開発を応援する](https://img.shields.io/badge/Sponsor-EA4AAA?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/ryuya0124)
