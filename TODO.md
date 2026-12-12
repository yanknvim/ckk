# CKK TODO / ロードマップ

ベースライン: v0.1 (`012ad53`)

## P0: 日常使いへの実戦投入（NixOS / `fcitx5`）

- [x] `flake.nix`: `packages.ckk`（`ckkd` / `ckk-cli`、`libllama` リンク解決）を追加
- [x] `flake.nix`: `packages.fcitx5-ckk` に `ckkd` パスを埋め込み、`PATH` 非依存で自動起動
- [ ] `flake.nix`: `nixosModules.default` / `homeManagerModules.default`（`fcitx5` 登録 + `ckkd.service`）を提供
- [ ] Wayland 実アプリ検証（ブラウザ / エディタ / ターミナルで左右文脈・リングバッファ・カーソル移動／フォーカス切替時 `reset` を確認）

## P1: 変換品質・レイテンシ（Zenz 推論 & 辞書）

- [ ] Beam Search 候補の後処理・ノイズ除去（末尾の余分な記号・暴走出力をフィルタ／ペナルティ化）
- [ ] 2 回目 `Space` の 0ms 化（`▽` 中の Greedy 完了後に裏スレッドで Beam Search を先読み）
- [ ] 定量ベンチマーク `ckk-cli bench`（同音異義語・送り仮名なし活用・左右文脈・複合語の Top-1 的中率と p50/p95 レイテンシ）
- [x] `ckkd` の辞書をセッション横断で `Arc<RwLock<DictionaryManager>>` 共有化（メモリ削減＋学習の即時共有）
- [ ] `learning.json` の文脈ブースト重み・文脈テール長（現在 4 文字）を実打鍵でチューニング
- [ ] GPU オフロード設定（`n_gpu_layers`）の `config.toml` 対応

## P2: 入力体験・SKK 機能・配布

- [x] **日英混じり入力**: 日本語モードのまま英単語・識別子をシームレスに入力／変換（`Shift + 英字` で一時英語、`Enter` / `Space` / `;` 連鎖確定）
- [ ] **インライン辞書登録**: `▼` 末尾または専用キーから `user.jisyo` へ直接登録
- [ ] **後置変換（要否検討）**: `;` 押し忘れ時に直前のひらがな列を `▽` へ引き上げ
- [ ] **SKK 補助機能**: 候補ラベルキー（`a s d f j k l` 等）直接選択・全角英数 `L`・数値変換 `#`（半角カタカナ `Ctrl-q` は実装済み）
- [ ] **Zenz モデル初回自動ダウンロード**: モデル未配置の初回起動時に `ckkd` 裏スレッドで `.part` へ取得 → アトミック `rename` → `SwappableConverter` で無停止ホットスワップ（`zenz.auto_download = true` 既定・カスタムパス保護・`flake.nix` で `curl` ラップ・`status` に状態表示）
- [ ] **セットアップ・設定拡張**: `ckk-cli init`（設定雛形＋モデル案内）、キーバインド変更、AZIK プリセット
- [ ] **非 Nix 環境向け配布**: `llama.cpp` の静的リンク同梱（事前 `llama-cpp` 導入不要で現行速度を維持）

## P3: 運用安定性・テスト基盤

- [x] `fcitx5-ckk`: `CkkClient` の 1 バイト `recv` をバッファ読み込み化
- [x] `ckkd`: `SIGINT` / `SIGTERM` でソケット削除と学習データ保存を確実に実行
- [ ] `ckkd`: 長時間稼働時の切断済み・アイドルセッション GC
- [ ] テスト・CI: `ckkd` ソケット統合テスト、`fcitx5-ckk` キー／UTF-8 分割テスト、`nix flake check`
- [ ] `ckk-cli` の整理・削除（`fcitx5` 実機検証の完了後、`download-model` / `status` / `convert` 等必要な機能のみ `ckkd` へ統合し、`ckk-cli` と `crossterm` 依存を廃止）
