# 同梱サードパーティライセンス

このアプリはFFmpeg（LGPLビルド）と、そのビルドにリンクされたライブラリを
同梱しています。各コンポーネントのライセンスは次のとおりです。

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

## ソースの入手

LGPLの条件に従い、同梱バイナリに対応するソースを入手できる場所を次に示します。

- FFmpeg: https://ffmpeg.org/download.html（同梱版はn8.1.4系）
- ビルド設定は `scripts/ffmpeg-minimal.sh` にあります（`configure` のフラグ一式）
- 各ライブラリのソース： 上表の入手元

## 問い合わせ

ライセンスに関する問い合わせは、リポジトリのIssueで受け付けます。
