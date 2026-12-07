# 同梱サードパーティライセンス

このアプリはFFmpeg（LGPLビルド）と、そのビルドにリンクされたライブラリ、
およびUI用のフォント（Notoフォント）を同梱しています。各コンポーネントの
ライセンスは次のとおりです。

| コンポーネント                                                                            | ライセンス                            | 入手元                                   |
| ----------------------------------------------------------------------------------------- | ------------------------------------- | ---------------------------------------- |
| FFmpeg（libavcodec / libavformat / libavfilter / libavutil / libswscale / libswresample） | LGPL v2.1 以降（`--enable-gpl` なし） | https://ffmpeg.org/                      |
| SVT-AV1（`libSvtAv1Enc`）                                                                 | BSD-3-Clause                          | https://gitlab.com/AOMediaCodec/SVT-AV1  |
| LAME（`libmp3lame`）                                                                      | LGPL v2 以降                          | https://lame.sourceforge.io/             |
| dav1d（`libdav1d`）                                                                       | BSD-2-Clause                          | https://code.videolan.org/videolan/dav1d |
| libmpg123                                                                                 | LGPL v2.1                             | https://www.mpg123.de/                   |
| libiconv                                                                                  | LGPL v2.1                             | https://www.gnu.org/software/libiconv/   |
| zlib（`libz`）                                                                            | zlib License                          | https://zlib.net/                        |
| MinGW-w64 ランタイム（`libwinpthread` ほか）                                              | MIT / BSD 系                          | https://www.mingw-w64.org/               |
| Noto Sans JP（`NotoSansJP-VF.woff2`）                                                     | SIL OFL 1.1                           | https://github.com/google/fonts          |
| Noto Sans（`NotoSans-VF.woff2`）                                                          | SIL OFL 1.1                           | https://github.com/google/fonts          |
| Noto Sans Mono（`NotoSansMono-VF.woff2`）                                                 | SIL OFL 1.1                           | https://github.com/google/fonts          |

## 同梱フォント

UIのフォントはアプリへ同梱しており、外部の配信元へは接続しません。OFL 1.1の
全文と著作権表示は `LICENSE_FONTS_OFL.txt` にあります。ダウンロードしたTrueType
ファイルはWOFF2コンテナへ詰め替えただけで、グリフとメトリクスは変更していません。

## ソースの入手

LGPLの条件に従い、同梱バイナリに対応するソースを入手できる場所を次に示します。

- FFmpeg: https://ffmpeg.org/download.html（同梱版はn8.1.4系）
- ビルド設定は `scripts/ffmpeg-minimal.sh` にあります（`configure` のフラグ一式）
- 各ライブラリのソース： 上表の入手元

## 問い合わせ

ライセンスに関する問い合わせは、リポジトリのIssueで受け付けます。
