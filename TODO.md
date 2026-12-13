# CKK TODO / ロードマップ

ベースライン: `1100065`（v0.1 + 日英混じり・半角カタカナ・`macos-ckk`・`fcitx5` モード UI まで実装済み）

優先度方針: **日常常用と安全網（P0） → 計測ベースの変換品質・速度改善（P1） → 実用機能と初回体験（P2） → 外部公開・長期運用・整理（P3）**

## P0: 日常使いへの実戦投入 & 開発ガードレール

1. [ ] `flake.nix`: `nixosModules.default` / `homeManagerModules.default`（`fcitx5-ckk` 登録 + `ckkd` user service）を提供
2. [ ] 実アプリ検証（Linux Wayland / macOS のブラウザ・エディタ・ターミナルで前後文脈取得、リングバッファ、フォーカス／カーソル移動時の `commit` / `reset`、ショートカット透過を確認）
3. [ ] GPU オフロード設定（`n_gpu_layers`）の `config.toml` 対応（`zenz_llama.c` の固定値 `0` を設定化し、特に macOS Apple Silicon / Metal での高速化を有効化）
4. [x] 最小 CI（GitHub Actions）の構築（`cargo test --workspace` / `clippy` / `nix flake check` / macOS での `macos-ckk` ビルド＆テスト）

## P1: 変換品質・レイテンシの改善ループ（Zenz 推論 & 辞書）

1. [ ] 定量ベンチマーク `ckk-cli bench`（同音異義語・送り仮名なし活用・左右文脈・複合語の Top-1 的中率と p50/p95 レイテンシを計測する基準線を作成）
2. [ ] Beam Search 候補の後処理・ノイズ除去（末尾の余分な記号・暴走出力・重複のフィルタ／ペナルティ化）
3. [ ] 2 回目 `Space` の 0ms 化（`▽` 中の Greedy 完了後に裏スレッドで Beam Search を先読み。あわせて `ckkd` の単一 `Mutex<DaemonState>` による推論中ロック競合も見直し）
4. [ ] `learning.json` のチューニング（実打鍵データ＋`bench` 結果をもとに文脈ブースト重み・文脈テール長［現在 4 文字］を調整）

## P2: 常用時のストレス解消・SKK 機能・初回体験

1. [ ] 設定・ユーザー辞書のホットリロード（`ckkd` に `reload` RPC / `SIGHUP` を追加し、`macos-ckk` メニュー等から編集後に再起動なしで反映）
2. [ ] インライン辞書登録（`▼` 末尾または専用キーから `user.jisyo` へ直接登録。あわせて登録済みエントリの削除・一覧手段を検討）
3. [ ] SKK 補助機能（優先順: ① 候補ラベルキー `a s d f j k l` 等による直接選択［`fcitx5-ckk` / `macos-ckk` UI 連動］→ ② 全角英数 `L`（実装済み）→ ③ 数値変換 `#`）
4. [ ] Zenz モデル初回自動ダウンロード（モデル未配置の初回起動時に `ckkd` 裏スレッドで `.part` へ取得 → アトミック `rename` → `SwappableConverter` で無停止ホットスワップ。`zenz.auto_download = true` 既定・カスタムパス保護・`flake.nix` で `curl` ラップ・`status` に状態表示）

## P3: 運用安定性・外部配布・整理（v1.0 向け）

1. [ ] 長時間稼働対策・テスト拡充（`ckkd` の切断済み／アイドルセッション GC、複数クライアント・異常系ソケット統合テスト、`fcitx5-ckk` のキー変換／UTF-8 分割テスト）
2. [ ] セットアップ・設定拡張（`ckk-cli init` による設定雛形生成＋モデル案内、キーバインド変更、AZIK プリセット）
3. [ ] 外部配布パッケージ整備
   - Linux 非 Nix 環境向け: `llama.cpp` の静的リンク同梱（事前 `llama-cpp` 導入不要で現行速度を維持）
   - macOS 向け: Homebrew Formula / Cask や `.dmg` / `.pkg` 配布手順の整備
4. [ ] `ckk-cli` の整理・スリム化（`bench` や実機検証の完了後、`download-model` / `status` / `convert` 等必要な機能のみ `ckkd` へ統合し `ckk-cli` と `crossterm` 依存を廃止するか判断）

## 保留（要否検討）

- [ ] 後置変換（`;` 押し忘れ時に直前のひらがな列を `▽` へ引き上げ。決定論的・ブラインドタッチ安全の原則との折り合いを常用後に判断）

## 完了済み（主な項目）

- [x] `flake.nix`: `packages.ckk`（`ckkd` / `ckk-cli`、`libllama` リンク解決）を追加
- [x] `flake.nix`: `packages.fcitx5-ckk` に `ckkd` パスを埋め込み、`PATH` 非依存で自動起動
- [x] `ckkd`: 辞書をセッション横断で `Arc<RwLock<DictionaryManager>>` 共有化（メモリ削減＋学習の即時共有）
- [x] `ckkd`: `SIGINT` / `SIGTERM` でソケット削除と学習データ保存を確実に実行
- [x] `fcitx5-ckk`: `CkkClient` の 1 バイト `recv` をバッファ読み込み化
- [x] `fcitx5-ckk`: 入力モードインジケータ、ステータスメニュー、モード別アイコンを追加
- [x] 日英混じり入力（`Shift + 英字` で一時英語、`Enter` / `Space` / `;` 連鎖確定）
- [x] 半角カタカナモード `Ctrl-q` および `▽` 中の半角カタカナ変換
- [x] `macos-ckk`: Swift `InputMethodKit` フロントエンド（`CKK.app`）と CKK ロゴアセットを追加
