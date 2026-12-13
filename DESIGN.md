# CKK — Complicated Kana to Kanji conversion program

SKK ライクな即確定リズムと、ニューラルかな漢字変換モデル **Zenz（v3.2）** の前後文脈変換を組み合わせた日本語 IME。

## 設計原則

- **純 SKK リズム × Zenz 頭脳**: `;kyou<Space>haii;tenki<Space>desune` のリズムを保ちつつ、
  1. 送り仮名用の 2 回目 Shift を撤廃（`;kaku<Space>` → `書く`）
  2. 左文脈（`\uEE02`）＋右文脈（`\uEE07`）による `<Space>` 1 回での同音異義語一発的中
  3. 複合語・辞書未登録語への対応
- **決定論的・ブラインドタッチ安全**: `▽` 中は `<Space>` / `Tab` 以外で勝手に漢字確定しない。1 回目 `Space` は常に第 1 候補で `▼` 遷移。

## キー操作（v1）

- モード: 通常ひらがな / `q` カタカナ（`▽` 中はカタカナ一発確定） / `Ctrl-q` 半角カタカナ（`▽` 中は半角カタカナ一発確定） / `l` 半角英数（`Ctrl-j` で復帰） / `Shift-l` 全角英数（英数字・スペースを全角化、`Shift-l` / `Ctrl-j` で復帰） / `/` abbrev
- 日英混じり（`Shift + 英字` で一時英語入力）:
  - 大文字・小文字・数字・記号をそのまま入力（`Rust`, `TypeScript`, `API` 等）
  - `Enter` / `Ctrl-j`: 英字を確定してひらがな復帰
  - `Space`: 半角スペース付きで確定してひらがな復帰
  - `;`: 英字を確定して即座に `▽` 変換開始へ連鎖（例: `API;sekkei<Space>` → `API設計`）
- `▽`（読み入力中、`;` で開始）:
  - `Space`: 第 1 候補で `▼` へ遷移（先読み済みなら 0ms）
  - `Tab`: プレビュー第 1 候補を即確定して通常モードへ
  - `Enter` / `Ctrl-j`: ひらがなのまま確定
  - 2 回目 `Shift`（大文字）: 小文字の読みへそのまま追加（送り仮名サブ状態なし）
  - 句読点（`,` `.`）: 読みに含める
  - `Ctrl-g`: 読みを破棄して通常モードへ
- `▼`（候補選択中）:
  - `Space`: 次候補 / `x`: 前候補
  - `Enter` / `Ctrl-j`: 選択中候補を確定
  - 通常文字: 暗黙確定＋その文字を入力
  - `Backspace` / `Ctrl-g`: `▽` に戻る（読み保持）

## コンポーネント構成

- `crates/ckk-core`: 状態機械・テーブル駆動ローマ字・4 層辞書マージ・Zenz（`llama.cpp`）推論
- `crates/ckkd`: Unix ドメインソケット（`$XDG_RUNTIME_DIR/ckkd.sock` / `/tmp/ckk-<uid>/ckkd.sock`）常駐デーモン
- `crates/ckk-cli`: 対話シミュレータ・単発変換・ベンチマーク・語彙登録・モデル取得 CLI
- `fcitx5-ckk/`: `ckkd` と通信する薄い C++ `fcitx5` アドオン（未起動時自動起動＋安全フォールバック）
- `macos-ckk/`: `ckkd` と通信する Swift `InputMethodKit` フロントエンド（`CKK.app`、前後文脈取得・デバウンスプレビュー・フローティング候補パネル）
- `flake.nix`: NixOS 向け開発シェル＆パッケージ定義
