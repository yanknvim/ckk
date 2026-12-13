<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="./assets/ckk-logo-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="./assets/ckk-logo-light.svg">
    <img alt="CKK" src="./assets/ckk-logo-light.svg" width="240">
  </picture>
</p>

# CKK — Complicated Kana to Kanji conversion program

SKK ライクな即確定リズムと、ニューラルかな漢字変換モデル **Zenz（v3.2）** の前後文脈変換を組み合わせた日本語 IME。

- **純 SKK リズム**: `;kyou<Space>haii;tenki<Space>desune.` のように変換しないひらがなを溜めず即確定し、`▼` 中の次の文字入力で暗黙確定します。
- **送り仮名 Shift 不要**: `KaKu` ではなく `;kaku<Space>` で「書く」、`;tabeta<Space>` で「食べた」に変換できます。
- **左右文脈（`\uEE02` / `\uEE07`）による一発的中**: `川にかかる | を渡る` の `はし` → `橋`、`ご飯を | で食べる` の `はし` → `箸` のように前後文脈から同音異義語を解決します。
- **2 段階デコード＋4 層辞書マージ**: `▽` 中は KV キャッシュ再利用の高速 Greedy プレビュー、`▼` 展開時は Beam Search＋手動ユーザー辞書・自動学習・外部 `SKK-JISYO` を統合します。

詳細な設計は [DESIGN.md](./DESIGN.md) を参照してください。

## 構成

| パス | 役割 |
|---|---|
| `crates/ckk-core` | 状態機械・テーブル駆動ローマ字・4 層辞書マージ・`llama.cpp` Zenz 推論 |
| `crates/ckkd` | Unix ドメインソケット（`$XDG_RUNTIME_DIR/ckkd.sock` / `/tmp/ckk-<uid>/ckkd.sock`）常駐デーモン |
| `crates/ckk-cli` | リアルタイム TUI REPL・単発変換ベンチ・ユーザー辞書登録・モデル取得 CLI |
| `fcitx5-ckk` | `ckkd` と通信する薄い C++20 `fcitx5` アドオン（Linux 向け、自動起動＋安全フォールバック） |
| `macos-ckk` | `ckkd` と通信する Swift `InputMethodKit` フロントエンド（macOS 向け `CKK.app`、自動起動＋カスタム候補パネル） |
| `launchd` | macOS `LaunchAgent` テンプレート（`net.uneu.ckkd.plist.in`） |
| `flake.nix` | NixOS 向け開発シェル＆パッケージ定義 |

## クイックスタート（NixOS / Nix Flakes）

```bash
nix develop

# 1. Rust ワークスペースをビルド & テスト
cargo test --workspace
cargo build --release --workspace

# 2. zenz-v3.2-small (Q5_K_M) モデルを取得
./target/release/ckk-cli download-model --variant small

# 3. リアルタイム TUI REPL で打鍵感を試す
./target/release/ckk-cli repl

# 4. fcitx5 アドオンをビルド
cmake -B fcitx5-ckk/build -S fcitx5-ckk -G Ninja
cmake --build fcitx5-ckk/build
```

## クイックスタート（macOS）

前提: Rust ツールチェーン、Xcode Command Line Tools、`llama.cpp`（Homebrew）

```bash
brew install llama.cpp pkg-config

# 1. テスト＆CKK.app ビルド＋インストール（~/Library/Input Methods/CKK.app と ~/.local/bin/）
./macos-ckk/build.sh --test --install

# （任意）LaunchAgent で ckkd をログイン時常駐させる場合
./macos-ckk/build.sh --skip-rust --install --launchd

# 2. zenz-v3.2-small (Q5_K_M) モデルを取得
~/.local/bin/ckk-cli download-model --variant small

# 3. システム設定 -> キーボード -> テキスト入力「編集…」->「＋」->「日本語」から「CKK」を追加
```

- `CKK.app` 内に `ckkd` が同梱されており、未起動時は自動起動します（失敗しても入力はそのまま通過する安全フォールバック付き）。
- JIS キーボードの `英数` / `かな` キー、メニューバーからのモード切替（あ / ア / ｱ / A）、`⌘` / `⌥` ショートカット透過に対応しています。

## 主なキー操作（v1）

- **モード**: 通常ひらがな / `q` カタカナ（`▽` 中はカタカナ一発確定） / `Ctrl-q` 半角カタカナ（`▽` 中は半角カタカナ一発確定） / `l` 半角英数（`Ctrl-j` で復帰） / `Shift-l` 全角英数（`Shift-l` / `Ctrl-j` で復帰） / `/` abbrev
- **日英混じり（`Shift + 英字`）**: そのまま英単語（`Rust`, `TypeScript`, `API` 等）を入力 → `Enter` / `Ctrl-j` で確定、`Space` で半角スペース付き確定、`;` で確定しつつ即 `▽` 変換へ連鎖
- **`▽`（読み入力中、`;` で開始）**:
  - `Space`: 第 1 候補で `▼` へ遷移（先読み済みなら即表示）
  - `Tab`: ライブプレビューの第 1 候補を即確定
  - `Enter` / `Ctrl-j`: ひらがなのまま確定
  - `Ctrl-g` / `Esc`: 読みを破棄して通常モードへ戻る
- **`▼`（候補選択中）**:
  - `Space`: 次候補 / `x`: 前候補
  - `Enter` / `Ctrl-j`: 選択中候補を確定
  - 通常文字: 暗黙確定＋その文字を入力
  - `Backspace` / `Ctrl-g`: `▽` に戻る（読み保持）

## 設定

サンプル設定 [config/config.example.toml](./config/config.example.toml) を `~/.config/ckk/config.toml` にコピーしてカスタマイズできます（sticky shift キー、モデルパス、左右文脈長、Zenz プロフィール `\uEE03`、外部 `SKK-JISYO`、カスタムローマ字テーブルなど）。

## ライセンス

[MIT](./LICENSE)
