# AmeCompression フロントエンド (Frontend)

ReactとViteで構築された、Tauriデスクトップアプリの画面層です。ウィンドウ（`src-tauri/`）とは
`@tauri-apps/api` の `invoke` でやり取りし、HTTPサーバーは使いません。

## 🚀 主な特徴

- **React 19**: モダンなUIコンポーネントアーキテクチャ。
- **Tauri 2**: ウィンドウとネイティブ機能のシェル（`src-tauri/`、Windows x64のみ）。
- **Vite**: 超高速な開発サーバーおよびビルドツール。
- **Tailwind CSS**: 迅速なUI開発のためのユーティリティファーストなCSSフレームワーク（使用されている場合）。
- **Lucide React**: 美しく一貫性のあるアイコンセット。
- **i18next**: 包括的な国際化（多言語対応）サポート。

## 🛠️ 開発方法

### セットアップ

```bash
# 依存関係のインストール
npm install
```

### 開発モードでの実行

Tauriの開発モードでウィンドウを起動すると、Viteの開発サーバーがHMR有効で立ち上がります
（`src-tauri/tauri.conf.json` の `beforeDevCommand`）。

```bash
npm run tauri dev     # リポジトリ直下で実行
```

### ビルド

フロントエンドのアセットをコンパイルし、本番環境向けの準備を行います。

```bash
npm run build
```

インストーラーまで作る場合はリポジトリ直下で `npm run tauri build` を実行します。

## 🏗️ アーキテクチャ

- `src/`: Reactのソースコード。
- `src/services/desktop.ts`: `invoke` の呼び出しをまとめたアダプタ（ウィンドウが無い環境ではフォールバック）。
- `public/`: 静的アセット。
- `dist/`: コンパイルされた本番用ビルド（`npm run build` 実行後に生成）。

`electron/` ディレクトリは存在しません。デスクトップ側の処理はすべて `src-tauri/` のRustにあります。
