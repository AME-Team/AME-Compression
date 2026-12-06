# AmeCompression

FFmpeg (SVT-AV1) を使用した高性能な動画・音声圧縮ツール。
Electron、React、およびFlaskを活用した、モダンで直感的なインターフェースを提供します。

## 🚀 主な機能

- **モダンな Web インターフェース**: Electron + Reactにより、洗練されたレスポンシブな操作感を実現。
- **動画圧縮**: SVT-AV1を採用し、高い圧縮率と画質を両立。出力コンテナはMP4（既定）またはMKVを選択できます。
- **視覚品質チューニング**: SVT-AV1の `tune=0:enable-qm=1`（主観画質優先）と10-bitエンコードを切り替え可能。ソース動画の解像度・bit depth・ビットレートも自動解析して表示します。
- **音声圧縮**: 各種フォーマットを高品質なMP3 (libmp3lame) へ変換。
- **スマートツール**: 自動音量調整（ノーマライズ）およびノイズ除去機能を搭載。
- **バッチ処理**: 複数ファイルを同時に、進捗を確認しながら一括処理可能。
- **多言語対応**: 日本語と英語をサポート。

## 📥 インストール

### 1. 前提条件 (FFmpeg)

AmeCompressionは2種類のビルド形態で配布されています。

| ビルド種別       | 説明                                           | 対応プラットフォーム    |
| ---------------- | ---------------------------------------------- | ----------------------- |
| **バンドル版**   | FFmpeg バイナリ同梱 — 個別のインストール不要。 | Windows                 |
| **非バンドル版** | システムに FFmpeg のインストールが必要。       | Windows / macOS / Linux |

**非バンドル版**を使用する場合は、システムにFFmpegをインストールしてください。

- **Windows**: `choco install ffmpeg` または [FFmpeg.org](https://ffmpeg.org/download.html) からダウンロード
- **macOS**: `brew install ffmpeg`
- **Linux**: `sudo apt install ffmpeg libnss3 libatk1.0-0 libatk-bridge2.0-0 libcups2 libdrm2 libgtk-3-0 libgbm1 libasound2`

または、プロジェクトルートの `bin/` フォルダ内に `ffmpeg` と `ffprobe` の実行ファイルを配置することでも動作します（実行時に自動検出されます）。

### 2. ソースから実行

アプリケーションのルートディレクトリで以下のコマンドを実行します。

**macOS / Linux の場合:**

```bash
make dev
```

## 📄 ドキュメント

- [移行ガイド](documents/migration_guide.md) - アーキテクチャとセットアップの詳細。
- [開発計画](documents/development_plan.md) - プロジェクトのロードマップと目標。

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

配布物にはFFmpeg（BtbNのLGPLビルド）を同梱します。開発中は`AME_FFMPEG_DIR`でバイナリの場所を指定でき、未指定なら`PATH`の`ffmpeg`/`ffprobe`を使います。

生成されるインストーラーは未署名です。初回起動時にSmartScreenの警告が出る場合は「詳細情報」から実行してください（コード署名は今後の課題）。

## 🧪 テスト

```bash
# Rust（cargo-nextest）
cargo nextest run --workspace

# フロントエンド
npm --prefix frontend run typecheck
npm --prefix frontend run lint:strict
npm --prefix frontend run test

# 静的解析（CI と同じ一括実行）
pre-commit run --all-files
```

## 📄 ライセンス

このプロジェクトはMITライセンスの下で公開されています。

**バンドル版**を使用する場合は、FFmpegのライセンス情報 (LGPL v2.1+) について `LICENSE_FFMPEG.txt` も併せて確認してください。
