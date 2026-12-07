# Notes for certification

Paste the section below into the "Notes for certification" field of the
submission. It is written in English because the certification team reads it.

## Paste this

```text
AME Compression is an offline video and audio compressor for Windows x64.

HOW TO TEST
1. Launch the app from the Start menu. The main window opens on "Media".
2. Click the file picker and choose a short video (any MP4 works).
3. Leave the default quality setting and click "Start compression".
4. A progress dialog appears, the job finishes within a minute for a short
   clip, and the result row shows the output path and the size reduction.
5. The output file is written next to the source file by default.

WHAT THE APP NEEDS
- Microsoft Edge WebView2 runtime. It is preinstalled on Windows 11 and on
  updated Windows 10; the app fails to open the window if it is missing.
- No account, no sign-in, no licence key, no network connection.
- No administrator rights.

WHAT IT DOES NOT DO
- It does not collect telemetry, analytics or personal data.
- It does not contact any remote server. The video and audio never leave the
  device.
- It does not install drivers, services or startup tasks.

BUNDLED SOFTWARE
- FFmpeg (LGPL v2.1 or later, no GPL components) is bundled inside the package
  and invoked as a separate process. The licences ship in the package root
  (LICENSE_FFMPEG.txt, COPYING.LGPL-2.1.txt, THIRD_PARTY_LICENSES.md).
- Users can point the app at their own FFmpeg build with the AME_FFMPEG_DIR
  environment variable, which is how the LGPL relinking requirement is met.
- Noto Sans JP, Noto Sans and Noto Sans Mono (SIL OFL 1.1) are bundled as
  WOFF2 for the interface, so no font is fetched at runtime. The licence text
  ships as LICENSE_FONTS_OFL.txt.

WHERE THE APP WRITES
- Settings: the package's roaming AppData folder (MSIX redirection).
- Temporary two-pass log: the system temporary folder, removed when the job
  ends or is cancelled.
- Output files: the folder the user chooses, never the install folder.

TEST ACCOUNT
Not required. There is no sign-in.
```

## 日本語メモ

- 「テスト手順」は実際の画面順に書いています。申請前に実機で同じ順に操作し、文言と食い違わないことを確認します。
- WebView2の記述は、ランタイムを外した実機で起動失敗を再現できた場合だけ残します。再現できない場合は「必要」と断定せず、同梱物の説明へ書き換えます。
- 出力先の既定は入力ファイルと同じフォルダです（`crates/core/src/output.rs`）。
- 通信しないことは、WACKの実行結果と合わせて示します。
