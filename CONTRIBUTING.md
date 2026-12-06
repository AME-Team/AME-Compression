# AmeCompression への貢献方法 (Contributing)

AmeCompressionへの貢献に関心を持っていただき、ありがとうございます！このドキュメントでは、プロジェクトに貢献するためのガイドラインを説明します。

## 開発環境のセットアップ

### 前提条件

- Rust 1.100.1（`rust-toolchain.toml` で固定。`rustup` があれば初回ビルド時に自動導入されます）
- Python 3.12以降（移行完了までの保守用）
- [uv](https://docs.astral.sh/uv/) パッケージマネージャー
- FFmpeg（圧縮機能のテスト用）
- Git

### セットアップ

```bash
# リポジトリのクローン
git clone https://github.com/tarminjapan/AmeCompression.git
cd AmeCompression

# 依存関係のインストール
npm ci
npm ci --prefix frontend

# pre-commit フックのインストール (任意ですが推奨します)
# post-commit フックは AI レビューの streak リセットに必須です
pre-commit install --install-hooks -t pre-commit -t commit-msg -t pre-push -t post-commit
```

### プロジェクト構造

```text
AmeCompression/
├── crates/core/            # UI 非依存の純粋ロジック (Rust)
├── crates/ffmpeg/          # FFmpeg の起動・進捗・キャンセル (Rust, Phase 2)
├── src-tauri/              # Tauri 2 のシェルとコマンド (Rust, Phase 1)
├── frontend/               # React + TypeScript インターフェース
│   └── src/                # React ソースコード
├── scripts/                # ビルドおよびユーティリティスクリプト
└── Cargo.toml              # Cargo workspace と lint ゲート
```

## 開発フロー

### 1. ブランチの作成

```bash
git checkout main
git pull
git checkout -b feature/your-feature-name
```

### 2. 変更の実施

- 既存のスタイルに従い、クリーンで読みやすいコードを作成してください。
- 下記のコーディング規約に従ってください。

### 3. 品質チェックの実行

コミットする前に、すべての品質チェックを実行してください。

```bash
# フロントエンド: 静的解析（リント）
cd frontend && npm run lint:strict

# フロントエンド: フォーマットチェック
cd frontend && npm run format:check

# Rust: フォーマット / lint / doc
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items

# Rust: テストとカバレッジ（crates/core は 95% 以上）
cargo nextest run --workspace
cargo llvm-cov nextest --workspace --fail-under-lines 85
cargo llvm-cov nextest -p ame-core --fail-under-lines 95
```

**`src-tauri` は Linux でコンパイルできません**（GTK / WebKitの開発パッケージが必要）。上記の `cargo clippy` / `nextest` は `crates/*` に対してはLinuxでも通りますが、`src-tauri` を含む変更は **push 前に CI の `rust gate (windows-latest)` の結果を確認**してください。ローカルで確認できないぶん、`missing_docs` / `shadow_reuse` / `assert_is_empty` / 不要になった `#[expect]`（unfulfilled lint expectations）は目視で潰しておくと往復が減ります。`unused_qualifications` は `[workspace.lints.rust]` でdenyなので、テスト内で `std::path::PathBuf::from` のように完全修飾すると落ちます（import済みなら短い名前で書く）。

Rustのゲートは `.github/workflows/rust.yml`（`windows-latest`）と同一です。`#[allow]` は禁止で、抑制が必要な場合は `#[expect(lint, reason = "...")]` を使ってください。`scripts/check_suppression_comments.py` がpre-commitで検査します。

### 4. コミットとプッシュ

```bash
git add .
git commit -m "変更内容の説明"
git push -u origin feature/your-feature-name
```

### 5. プルリクエスト（PR）の作成

- `main` ブランチを対象としたPRを作成します。
- 変更点について明確な説明を記載してください。
- 関連するIssueがある場合は、それを参照してください。

## AI コードレビュー（AME AI Review System）

このプロジェクトでは、静的解析とAIレビューを組み合わせた二重ゲート（Dual-Gate）方式を採用しています。

### Gate 1: pre-commit（ローカル）

`git commit` 時にローカルでAIレビューが走ります。前段の静的解析（clippy / eslint / tscなど）を全てpassした場合のみAIレビューが実行されます。

- 指摘がある場合はコミットをブロックし、`CRITICAL` / `HIGH` / `MIDDLE` / `LOW` の重大度で指摘を表示します。
- `LOW` のみの指摘が2回連続した場合は無限ループ回避のためコミットが通ります。
- `SKIP=ai-precommit-review` による迂回は禁止されています（`ai-skip-guard` フックがブロック）。緊急時は `sudo` またはroot所有のバイパストークンのみ許可されます。
- エンジン（opencode / claude / antigravity）とモデルは `.ame-review/config.json` で設定できます。個人設定はGit管理対象外の `.ame-review/config.user.json` で上書きできます。

### Gate 2: PR レビュー（CI）

PRコメントでスラッシュコマンドを入力するとCI上でAIレビューが実行されます。

```text
/request-review     # PR 全体をレビュー（/review も可）
```

- PRコメントの返信（`@ame-ai-reviewer 修正しました`）で、そのスレッドだけに自動で追加指摘またはLGTMが返答されます（1返信 = 1 LGTM）。
- LGTMが届いたスレッドはResolveしてください。全スレッドResolve後に再度 `/request-review` で再レビューを依頼できます。
- 静的解析エラーが1件でもある場合はCircuit BreakerによりAIレビューがスキップされます。先に静的解析エラーを解消してください。
- レビューエンジン・モデル・思考量はGitHubリポジトリの **Variables**（`REVIEW_ENGINE` / `REVIEW_MODEL` / `REPLY_MODEL` / `REVIEW_THINKING`）で設定します。認証情報は **Secrets**（`OPENCODE_AUTH_B64` 等）にBase64で登録します。

### 参照バージョン（移動タグとローカル固定）

- ラッパ2件（`review_command.yml` / `review_reply.yml`）はhub（`AME-Team/AME-AI-Review-System`）の移動メジャータグ `v0` を参照します。リリースごとにタグが付け替えられるため、配布先での更新作業は不要です。
- タグの付け替えはhubの `release.yml` がアセット添付の成功後に行います。不変性が必要な場合は `ame-ai-reviewer init --ref v0.2.21` のようにリリースタグへ固定します（その場合は手作業の更新が必要になります）。
- Gate 1のwheelは `pyproject.toml` / `uv.lock` に固定します（現在v0.2.21）。CI（Gate 2）は移動タグを参照するため、更新直後はローカルとCIで版がずれ得ます。
- 追随は `ame-ai-reviewer sync` で行います（`sync --check` は差分確認のみ、差分ありexit 1 / 判定不能exit 2）。

## コーディング規約 (Coding Conventions)

### スタイル

- 静的解析は`pre-commit run --all-files`に集約しています（Rust: clippy / rustfmt、フロント： eslint / prettier）。
- Rustの整形は`cargo fmt`、フロントの整形は`prettier`に従ってください。
- Rustの公開APIにはdocコメント（`///`）を付け、`cargo doc`の警告をゼロにしてください。

### コード品質

- Rustは `cargo clippy -D warnings` をパスする必要があります。
- Rustの`cargo fmt --check`とフロントの`prettier --check`をパスさせてください。
- フロントのコードは `tsc --noEmit` をパスさせてください（警告はエラーとして扱います）。
- フロントエンドのコードは `eslint --max-warnings=0` をパスする必要があります。
- フロントエンドのコードは `prettier --check` をパスする必要があります。
- エラーを抑制するために `#[allow]`、`eslint-disable` などを使用**しないで**ください（Rustは`#[expect(..., reason = "...")]`のみ許可）。すべてのエラーは適切に修正する必要があります。エラー抑制用のコメントは厳しく禁止されています。
- すべてのテストに合格する必要があります。

### テスト

- 新しい機能を追加した場合は、テストを記述してください。
- Rustのテストは対象モジュール内の`#[cfg(test)]`に置き、`cargo nextest run --workspace`で実行します。
- フロントのテストは`frontend/src`内の`*.test.ts`に置き、`npm --prefix frontend run test`で実行します。

### 国際化 (i18n)

- GUI内のユーザー向け文字列はすべて翻訳システムを使用する必要があります。
- 新しいキーは `en.json` と `ja.json` の両方に追加してください。
- ドット記法（例： `"settings.title"`）を使用してください。
- 両方の言語ファイルに一致するキーがあることを確認してください。

## プルリクエストガイドライン

- PRは単一の機能追加またはバグ修正に絞ってください。
- 新しい機能についてはテストを含めてください。
- 必要に応じてドキュメントを更新してください。
- すべてのCIチェックが合格していることを確認してください。
- コードレビューのフィードバックには迅速に対応してください。

## バグや要望の報告 (Reporting Issues)

- バグの報告や機能の要望にはGitHub Issuesを使用してください。
- バグ報告の際は、再現手順を含めてください。
- PythonのバージョンとOSの情報を含めてください。

## ライセンス

貢献することにより、あなたのコードがMITライセンスの下でライセンスされることに同意したとみなされます。
