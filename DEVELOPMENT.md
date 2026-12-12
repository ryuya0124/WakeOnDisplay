# 開発

Rust の stable を使用します。最小バージョンは 1.92 です。

```bash
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
cargo run
```

配布物の生成には[cargo-packager](https://github.com/crabnebula-dev/cargo-packager)を使います。

```bash
cargo install cargo-packager --version 0.11.8 --locked
cargo build --locked --release
cargo packager --release --formats dmg  # macOS
cargo packager --release --formats nsis # Windows
```

タグ `v*` をpushすると、GitHub ActionsがWindows x64/ARM64とmacOS Universalの配布物をビルドし、GitHub Releaseへ公開します。macOSのDeveloper ID証明書はFastlane Matchで取得し、署名とApple公証を行います。

## 画面復帰の確認

テスト用アカウントでスクリプトフォルダが空であることを確認し、本体を起動したままディスプレイを消灯します。別の端末から誤った宛先、次に正しい宛先へWoLを連送します。誤った宛先では消灯が続き、正しい宛先では復帰処理が1回だけ記録されることを確認します。macOSでは `system_profiler SPDisplaysDataType` の各画面の `Display Asleep`、Windowsでは `GUID_CONSOLE_DISPLAY_STATE` の状態変化も確認します。署名やファイアウォールによってLAN受信の可否が変わるため、配布用ビルドでも確認します。
