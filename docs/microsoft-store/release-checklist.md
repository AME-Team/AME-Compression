# Store 提出前チェックリスト

コード側は `build-msix.yml` が揃えます。ここに残すのは、人間がWindows実機とPartner Centerで行う手順です。上から順に進めます。

## 1. artifactを取得する

CIの`MSIX`ワークフローが成功したら、実行IDを控えて取得します。

```powershell
gh run download <run-id> -n ame-compression-msix-x64 -D out
Get-FileHash out/*.msix -Algorithm SHA256
Get-Content out/inventory.txt
```

`inventory.txt`に次のファイルがあることを確認します。

- `ame-compression.exe`
- `ffmpeg.exe`と`ffprobe.exe`
- DLLが5個以上
- `LICENSE_FFMPEG.txt`、`COPYING.LGPL-2.1.txt`、`THIRD_PARTY_LICENSES.md`、`LICENSE_FONTS_OFL.txt`
- `AppxManifest.xml`と`Assets/`の各ロゴ

## 2. 実機へ入れる

検証機では、CIが生成した自己署名証明書を信頼済みにします。MSIXの展開はAppXSvc（SYSTEM）が検証するため、`CurrentUser`ではなく`LocalMachine`へ入れる必要があり、管理者のPowerShellが要ります。初回だけ必要です。

`<version>`はMSIXの4成分バージョン（例：`1.0.6.0`）です。`src-tauri/tauri.conf.json`の`version`へ`.0`を付けた値になります。

管理者のPowerShellで実行します。`CurrentUser`では`0x800B0109`で失敗することを実機で確認済みです。

```powershell
Import-Certificate -FilePath out/AME-Compression-dev.cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople
Add-AppxPackage -Path out/AME-Compression_<version>_x64_signed.msix
Get-AppxPackage AME-Software.AME-Compression | Format-List Name, PackageFullName, InstallLocation
```

起動して短い動画を1本圧縮し、次を確認します。

- 進捗ダイアログが出て、完了まで進む
- 出力ファイルが入力と同じフォルダにできる
- 設定を変えてアプリを再起動すると、変更が残っている

設定の保存先は、MSIXのリダイレクトによりパッケージ専用の領域になります。次のコマンドで実際のパスを確認します。

```powershell
Get-ChildItem "$env:LOCALAPPDATA\Packages\AME-Software.AME-Compression_*\LocalCache\Roaming\AmeCompression"
```

未パッケージ版の`%APPDATA%\AmeCompression\settings.json`は引き継がれません。初回起動は既定値から始まるため、移行時にその旨を案内します。

## 3. WACKを実行する

Windows SDKのApp Certification Kitを使います。パスは環境によって異なるため、先に存在を確認します。

```powershell
$appcert = "${env:ProgramFiles(x86)}\Windows Kits\10\App Certification Kit\appcert.exe"
& $appcert test -appxpackagepath out/AME-Compression_<version>_x64_signed.msix -reportoutputpath wack.xml
```

`wack.xml`を開き、FAILとWARNINGを確認します。FAILが残る場合は提出しません。WARNINGは内容を`certification-notes.md`へ追記して、審査側の判断材料にします。

## 4. Partner Centerへ提出する

1. 「新しい製品」で「MSIXまたはPWAアプリ」を選びます。予約済みの名前は`AME Compression`です。
2. パッケージとして未署名の`AME-Compression_<version>_x64.msix`をアップロードします。署名はStoreが行います。
3. 「プロパティ」でカテゴリを写真とビデオに設定します。
4. 「年齢区分」の質問票へ回答します。暴力、ギャンブル、通信のいずれも該当しません。
5. 「ストアの掲載情報」へ`store-listing.md`の内容を貼り、スクリーンショット4枚を追加します。
6. 「プライバシーポリシー」へ`privacy-policy.md`を公開したURLを入力します。
7. 「提出」を押し、審査結果を待ちます。

## 5. バージョンを上げるとき

MSIXのバージョンは4成分で、4成分目は0のままにします。`v*`タグからのビルドではタグ名（`v1.2.3`）が版の源になり、手動実行とPRでは`src-tauri/tauri.conf.json`の`version`を使います。どちらの経路でも`build_msix.ps1`が`1.2.3.0`の形へ変換します。同じバージョンは再アップロードできないため、修正のたびに3成分目を上げます。

## 6. 提出後の確認

- Storeの審査が通ったら、Store経由で入れて起動と1本の圧縮を再確認します。
- 配布ページのスクリーンショットと説明が`store-listing.md`と一致していることを確認します。
- 問題が出た場合は、このチェックリストへ再発条件を追記します。
