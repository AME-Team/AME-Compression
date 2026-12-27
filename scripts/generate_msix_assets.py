#!/usr/bin/env python3
"""Microsoft Store 用の MSIX アイコンアセットを生成する。

素材は `assets/app-icon.png`（1024px の元画像）で、無い場合だけ
`src-tauri/icons/icon.ico` の最大サイズへ落とします。生成物は
`packaging/msix/assets/` にコミットし、CI はこのスクリプトを実行しません
（CI に画像処理の依存を持ち込まないため）。

必要なもの：Pillow（`python -m pip install pillow`）。実行はリポジトリの
ルートから：

    python scripts/generate_msix_assets.py

`sizes` は Store 提出とタイル表示に必要な最小限です。targetsize は
Windows がスケーリング時に選ぶ派生サイズで、無い場合は基本サイズが
引き伸ばされます。
"""

from __future__ import annotations

import sys
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SOURCE_PNG = ROOT / "assets" / "app-icon.png"
SOURCE_ICO = ROOT / "src-tauri" / "icons" / "icon.ico"
DEST = ROOT / "packaging" / "msix" / "assets"

# 基本ロゴ。Store 提出で必須の 4 種に、タイルが参照する 2 種を加える。
SQUARE_LOGOS = {
    "Square44x44Logo.png": 44,
    "Square71x71Logo.png": 71,
    "Square150x150Logo.png": 150,
    "Square310x310Logo.png": 310,
    "StoreLogo.png": 50,
}

# `Square44x44Logo.targetsize-<n>.png` として書き出す派生サイズ。
TARGET_SIZES = (16, 24, 32, 48, 71, 89, 107, 142, 150, 284, 310)

# ワイドタイル。アイコンは中央に置き、余白は透明のまま残す。
WIDE = ("Wide310x150Logo.png", 310, 150)


def source_path() -> Path:
    """生成に使う元画像のパスを返す。"""
    if SOURCE_PNG.is_file():
        return SOURCE_PNG
    return SOURCE_ICO


def load_source() -> Image.Image:
    """元画像を RGBA で返す。PNG があればそれを優先する。"""
    if SOURCE_PNG.is_file():
        with Image.open(SOURCE_PNG) as master:
            return master.convert("RGBA")
    with Image.open(SOURCE_ICO) as ico:
        sizes = ico.info.get("sizes") or {ico.size}
        largest = max(sizes, key=lambda size: size[0] * size[1])
        # Pillow は実行時に ICO のフレーム一覧を `.ico` として付けるが、
        # 型スタブには載っていないため属性経由で取り出す。
        frames = getattr(ico, "ico")
        image: Image.Image = frames.getimage(largest)
        return image.convert("RGBA")


def resize_tile(source: Image.Image, size: tuple[int, int]) -> Image.Image:
    """アスペクト比を保って収め、余白を透明で埋める。"""
    width, height = size
    scaled = source.copy()
    scaled.thumbnail((width, height), Image.Resampling.LANCZOS)
    canvas = Image.new("RGBA", (width, height), (0, 0, 0, 0))
    canvas.paste(
        scaled,
        ((width - scaled.width) // 2, (height - scaled.height) // 2),
        scaled,
    )
    return canvas


def main() -> int:
    """Microsoft Store 用の MSIX アイコンアセットを生成する。"""
    origin = source_path()
    if not origin.is_file():
        print(f"素材が見つかりません: {origin}", file=sys.stderr)
        return 1

    DEST.mkdir(parents=True, exist_ok=True)
    source = load_source()
    print(f"素材: {origin} ({source.width}x{source.height})")

    for name, edge in SQUARE_LOGOS.items():
        resize_tile(source, (edge, edge)).save(DEST / name)
        print(f"  {name}  {edge}x{edge}")

    for edge in TARGET_SIZES:
        name = f"Square44x44Logo.targetsize-{edge}.png"
        resize_tile(source, (edge, edge)).save(DEST / name)
        print(f"  {name}  {edge}x{edge}")

    wide_name, wide_width, wide_height = WIDE
    resize_tile(source, (wide_width, wide_height)).save(DEST / wide_name)
    print(f"  {wide_name}  {wide_width}x{wide_height}")

    return 0


if __name__ == "__main__":
    sys.exit(main())
