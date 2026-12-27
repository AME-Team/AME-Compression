# AmeCompression

FFmpeg (SVT-AV1) を使用した高性能な動画・音声圧縮ツール。
Tauri 2、Rust、Reactを活用した、モダンで直感的なインターフェースを提供します。

## 🚀 主な機能

- **モダンなデスクトップ UI**: Tauri 2 + Reactにより、軽量でレスポンシブな操作感を実現。
- **動画圧縮**: SVT-AV1を採用し、高い圧縮率と画質を両立。出力コンテナはMP4（既定）またはMKVを選択できます。
- **視覚品質チューニング**: SVT-AV1の `tune=0:enable-qm=1`（主観画質優先）と10-bitエンコードを切り替え可能。ソース動画の解像度・bit depth・ビットレートも自動解析して表示します。
- **音声圧縮**: 各種フォーマットを高品質なMP3 (libmp3lame) へ変換。
- **スマートツール**: 自動音量調整（ノーマライズ）およびノイズ除去機能を搭載。
- **バッチ処理**: 複数ファイルを同時に、進捗を確認しながら一括処理可能。
- **多言語対応**: 日本語と英語をサポート。

## 📥 インストール

### 1. 前提条件 (FFmpeg)

AmeCompressionは次の1種類のみを配布しています。

| ビルド種別     | 説明                                                      | 対応プラットフォーム |
| -------------- | --------------------------------------------------------- | -------------------- |
| **バンドル版** | 自前の最小ビルド FFmpeg（LGPL v2.1+）を同梱。追加導入不要 | Windows x64          |

FFmpegを別途インストールする必要はありません。macOS / Linux向けのビルドと、システムのFFmpegを使う非バンドル版は提供していません（`src-tauri` のバンドル設定と同梱FFmpegのビルドはいずれもWindows前提です）。

### 2. ソースから実行

アプリケーションのルートディレクトリで以下を実行します（Windows x64前提）。

```bash
npm ci
npm ci --prefix frontend
npm run tauri dev
```

`make dev` は同じ処理（`npm ci` → `npm run tauri dev`）を行うショートカットですが、**素の Windows には `make` が入っていない**ため、コマンドが見つからない場合は上の3行を使ってください。

### 3. バンドル版をビルド

`src-tauri/binaries/` に同梱用の最小FFmpeg（`ffmpeg.exe` / `ffprobe.exe` / DLL群）が必要です。CIのartifactをそのまま置くのが最短です。

```bash
gh run download -n ffmpeg-minimal-win64 -D src-tauri/binaries
npm run tauri build -- --config src-tauri/tauri.bundle.json
```

このディレクトリが空のままバンドル設定を渡すと、`resource path binaries\ffprobe.exe doesn't exist` でビルドが止まります（`tauri.bundle.json` がFFmpegをresourceとして同梱するため）。`src-tauri/binaries/` はリポジトリに含めず、コミットもしないでください。

## 🪵 ログ

`%LOCALAPPDATA%\AmeCompression\logs\app-YYYY-MM-DD.log` に、起動・終了・ジョブの状態・同梱FFmpegの引数と終了コードを書き出します。日付ごとに1ファイルで、7日分を過ぎたものは起動時に削除します。

- 書き出すのはローカルのみで、外部へ送信しません
- ファイルパスは切り分けに必要なので**そのまま**記録します（ユーザー名を含むことがあります）。共有するときは注意してください
- 不具合報告では、このファイルを1つ添付してもらえれば状況が追えます

## 📄 ドキュメント

- [移行の作業量レポート](documents/rust-migration-report.md) - Electron + FlaskからTauri 2 + Rustへの移行の実測記録（スナップショット）。
- [開発ガイド](AGENTS.md) - アーキテクチャ、品質ゲート、コマンド一覧。
- [コントリビューション](CONTRIBUTING.md) - ビルド環境の制約とレビューの受け方。
- [移行ガイド（アーカイブ）](documents/migration_guide.md) - Electron + Flask時代の記録。現在の構成とは異なります。

## 🖥️ GUI の使い方

1. **起動**: `npm run tauri dev`（開発時）またはビルド済みの実行ファイルを起動します。
2. **ファイルの追加**: 動画または音声ファイルをウィンドウにドラッグ＆ドロップします。
3. **設定**: 圧縮モード（品質優先/容量指定）、プリセット（速度）、ノイズ除去や音量調整を設定します。
   - **品質優先（CRF）**: CRF値で画質を指定します。従来の動作です。
   - **容量指定（2パス）**: 出力サイズを絶対サイズ（MB）か元サイズの割合（1〜100%）で指定します。
     割合はスライダーまたは数値入力で指定できます。
     目標サイズからビットレートを逆算し、2パスでエンコードします。所要時間は品質優先の約2倍です。
4. **実行**: 出力先フォルダを選択し、**開始** ボタンをクリックします。

## 🛠️ 開発とビルド

必要なもの：Rust（`rust-toolchain.toml` のツールチェーン）、Node.js 22、WindowsではWebView2（Windows 10/11は標準で入っています）。

```bash
# 依存関係の取得
npm ci
npm ci --prefix frontend

# 開発（Tauri + Vite）
npm run tauri dev

# 配布物（NSIS インストーラーと MSI）
# 出力: target/release/bundle/nsis / msi
npm run tauri build
```

配布物にはFFmpeg（`scripts/ffmpeg-minimal.sh` でビルドする最小構成、LGPL v2.1+）を同梱します。開発中は`AME_FFMPEG_DIR`でバイナリの場所を指定でき、未指定なら`PATH`の`ffmpeg`/`ffprobe`を使います。

生成されるインストーラーは未署名です。初回起動時にSmartScreenの警告が出る場合は「詳細情報」から実行してください（コード署名は今後の課題）。

### 3. Microsoft Store（MSIX）

Microsoft Storeへの掲載はいったん保留中です。そのため`v*`タグのリリースではMSIXを作らず、必要になったときだけ`MSIX`ワークフローを手動で実行してください。

MSIXは、`MSIX`ワークフロー（`.github/workflows/build-msix.yml`）が`tauri build`の成果物から組み立てます。手元で作る場合は、同梱FFmpegを`src-tauri/binaries`へ置いたうえで次のコマンドを実行します。

```powershell
npm run tauri build -- --config src-tauri/tauri.bundle.json
pwsh scripts/build_msix.ps1 -SkipBuild
```

出力は`dist/msix/`です。Store提出までの手順と、実機でのWACK実行は`docs/microsoft-store/release-checklist.md`にまとめています。

## 🧪 テスト

```bash
# Rust（cargo-nextest）
cargo nextest run --workspace

# フロントエンド
npm --prefix frontend run typecheck
npm --prefix frontend run lint:strict
npm --prefix frontend run test

# 静的解析（CI と同じ一括実行。全拡張子・フォーマット・依存監査）
uv sync --locked --group dev
pre-commit run --all-files
```

## 📄 ライセンス

このプロジェクトはMITライセンスの下で公開されています。

**バンドル版**を使用する場合は、FFmpegのライセンス情報 (LGPL v2.1+) について `LICENSE_FFMPEG.txt` も併せて確認してください。
