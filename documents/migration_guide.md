# AmeCompression 移行ガイド（アーカイブ）

> **この文書は移行途中（Python sidecar を残していた時期）の記録です。現在の構成とは異なります。**
> 現在はTauri 2 + Rustで、Pythonランタイムは同梱していません。配布対象はWindows x64のみです。
> 現在の手順は [README](../README.md) / [AGENTS.md](../AGENTS.md) / [CONTRIBUTING.md](../CONTRIBUTING.md) を参照してください。
> 移行の実測記録は [作業量レポート](rust-migration-report.md) にあります。

## 当時の構成

- **シェル**: Electron（後にTauri 2へ置き換え）
- **フロントエンド**: React (TypeScript) + Vite
- **バックエンド**: Flask API (Python)、`localhost:5000` で待ち受け
- **連携**: REST API。シェルがPythonをサイドカーとして起動していた

Python GUI（CustomTkinter）からWeb技術へ移行したことで、UIの応答性と関心の分離が改善された。その後、配布サイズ・起動時間・ランタイムの二重化を理由に、Tauri 2 + Rustへ置き換えた（#289）。

## 当時のセットアップ手順（参考）

```bash
# バックエンド（Python sidecar）
uv sync --extra dev
uv run python -m backend --api --port 5000 --config dev

# フロントエンド
npm ci
npm ci --prefix frontend
npm run tauri dev
```

FFmpegは`PATH`またはプロジェクトルートの`bin/`から検出していた（`bin/`は現在存在しない）。

## 当時の制約

- ポート`5000`の競合に注意が必要だった（macOSのAirPlayレシーバーなどが使用する）
- CORSでTauriのWebViewとVite開発サーバーからのリクエストだけを許可していた
- リリースは`pyproject.toml`と`frontend/package.json`の両方のバージョン更新が必要だった

## 現在との違い

| 項目         | 当時                       | 現在（Tauri 2 + Rust）    |
| ------------ | -------------------------- | ------------------------- |
| シェル       | Electron → Tauri 2（移行中） | Tauri 2（WebView2を共有） |
| バックエンド | Python / Flask             | Rust（`crates/*`）        |
| 常駐プロセス | Electron 5 + Python 4      | native 1 + WebView2 6     |
| FFmpeg       | 同梱（フルビルド）         | 同梱（最小ビルド）        |
| 配布対象     | Windows / macOS / Linux    | Windows x64               |
