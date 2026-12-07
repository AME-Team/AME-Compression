<#
.SYNOPSIS
    Tauri のビルド成果物から Microsoft Store 提出用の MSIX を組み立てる。

.DESCRIPTION
    `tauri build`（`src-tauri/tauri.bundle.json` を重ねた構成）が出力した
    実行ファイルと、同梱 FFmpeg（`src-tauri/binaries`）、ライセンス 3 点、
    `packaging/msix/assets` のロゴを 1 つのレイアウトへ集め、
    `MakeAppx.exe` で `.msix` に固める。ペイロードが欠けていれば
    パッケージを作る前に停止する。

    既定は Store 提出用の未署名パッケージ（Store が署名する）。
    `-CertThumbprint` か `-CertPath` を渡すと、検証用の署名済みコピーも
    作る（`*_signed.msix`）。

.PARAMETER Version
    MSIX のバージョン。省略時は `src-tauri/tauri.conf.json` の `version`。
    `X.Y.Z` は `X.Y.Z.0` に変換する。

.PARAMETER SkipBuild
    既に `tauri build` が済んでいる場合に、ビルドを省略する。

.PARAMETER CertThumbprint
    署名に使う証明書の拇印（現在のユーザーの証明書ストア）。

.PARAMETER CertPath
    署名に使う PFX のパス。パスワードは `-CertPassword` か
    環境変数 `MSIX_CERT_PASSWORD` から取る。

.EXAMPLE
    pwsh scripts/build_msix.ps1 -SkipBuild

.EXAMPLE
    pwsh scripts/build_msix.ps1 -CertThumbprint 0123456789ABCDEF0123456789ABCDEF01234567
#>
[CmdletBinding(DefaultParameterSetName = 'Unsigned')]
param(
    [string]$Version,
    [string]$BundleConfig = 'src-tauri/tauri.bundle.json',
    [string]$BinariesDir = 'src-tauri/binaries',
    [string]$StageDir = 'dist/msix/stage',
    [string]$OutDir = 'dist/msix',
    [string]$Architecture = 'x64',
    [switch]$SkipBuild,
    [Parameter(ParameterSetName = 'Thumbprint')]
    [string]$CertThumbprint,
    [Parameter(ParameterSetName = 'Pfx')]
    [string]$CertPath,
    [Parameter(ParameterSetName = 'Pfx')]
    [string]$CertPassword
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoRoot = Split-Path -Parent $PSScriptRoot
$RequiredLicenses = @(
    'LICENSE_FFMPEG.txt',
    'THIRD_PARTY_LICENSES.md',
    'COPYING.LGPL-2.1.txt',
    'LICENSE_FONTS_OFL.txt'
)
$RequiredAssets = @{
    'StoreLogo.png'         = @(50, 50)
    'Square44x44Logo.png'   = @(44, 44)
    'Square71x71Logo.png'   = @(71, 71)
    'Square150x150Logo.png' = @(150, 150)
    'Square310x310Logo.png' = @(310, 310)
    'Wide310x150Logo.png'   = @(310, 150)
}
$MinimumDllCount = 5

function Write-Step {
    param([string]$Message)
    Write-Host "==> $Message"
}

function Resolve-RepoPath {
    param([string]$Path)
    if ([System.IO.Path]::IsPathRooted($Path)) {
        return $Path
    }
    return Join-Path $RepoRoot $Path
}

function ConvertTo-MsixVersion {
    param([string]$RawVersion)
    $parts = @($RawVersion.Split('.'))
    if ($parts.Count -gt 4) {
        throw "MSIX のバージョンは 4 成分までです: $RawVersion"
    }
    while ($parts.Count -lt 4) {
        $parts += '0'
    }
    foreach ($part in $parts) {
        if ($part -notmatch '^\d+$') {
            throw "MSIX のバージョンに数値以外の成分があります: $RawVersion"
        }
    }
    if ($parts[3] -ne '0') {
        throw "MSIX の 4 成分目（リビジョン）は 0 である必要があります: $RawVersion"
    }
    return ($parts -join '.')
}

function Get-SdkTool {
    param([string]$Name)
    $FileName = "$Name.exe"
    $Candidates = @()
    if ($env:MSIX_SDK_BIN) {
        $Candidates += (Join-Path $env:MSIX_SDK_BIN $FileName)
    }
    $KitsRoot = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits/10/bin'
    if (Test-Path $KitsRoot) {
        $Versioned = Get-ChildItem -Path $KitsRoot -Directory |
            Where-Object { $_.Name -match '^\d+\.\d+\.\d+\.\d+$' } |
            Sort-Object { [version]$_.Name } -Descending
        foreach ($Directory in $Versioned) {
            $Candidates += (Join-Path $Directory.FullName "$Architecture/$FileName")
        }
    }
    foreach ($Candidate in $Candidates) {
        if (Test-Path $Candidate) {
            return $Candidate
        }
    }
    throw "Windows SDK の $FileName が見つかりません。Windows SDK を入れるか、MSIX_SDK_BIN に bin ディレクトリを指定してください。"
}

function Assert-FileExists {
    param([string]$Path, [string]$Description)
    if (-not (Test-Path $Path -PathType Leaf)) {
        throw "$Description がありません: $Path"
    }
}

function Get-PngSize {
    # PNG の IHDR から幅と高さを読む（System.Drawing は Windows 専用のため使わない）。
    param([string]$Path)
    $Bytes = [System.IO.File]::ReadAllBytes($Path)
    $Signature = @(0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A)
    if ($Bytes.Length -lt 24) {
        throw "PNG として読めません: $Path"
    }
    for ($Index = 0; $Index -lt $Signature.Count; $Index++) {
        if ($Bytes[$Index] -ne $Signature[$Index]) {
            throw "PNG のシグネチャが違います: $Path"
        }
    }
    if ([System.Text.Encoding]::ASCII.GetString($Bytes, 12, 4) -ne 'IHDR') {
        throw "PNG のヘッダー（IHDR）がありません: $Path"
    }
    $Width = ([int]$Bytes[16] -shl 24) -bor ([int]$Bytes[17] -shl 16) -bor ([int]$Bytes[18] -shl 8) -bor [int]$Bytes[19]
    $Height = ([int]$Bytes[20] -shl 24) -bor ([int]$Bytes[21] -shl 16) -bor ([int]$Bytes[22] -shl 8) -bor [int]$Bytes[23]
    return @($Width, $Height)
}

if ([System.Environment]::OSVersion.Platform -ne [System.PlatformID]::Win32NT) {
    throw 'MSIX のビルドは Windows でのみ実行できます（MakeAppx と署名が Windows 専用です）。'
}

$ConfigurationPath = Join-Path $RepoRoot 'src-tauri/tauri.conf.json'
Assert-FileExists -Path $ConfigurationPath -Description 'Tauri の設定ファイル'
$Configuration = Get-Content $ConfigurationPath -Raw | ConvertFrom-Json

if (-not $Version) {
    $Version = [string]$Configuration.version
}
$MsixVersion = ConvertTo-MsixVersion -RawVersion $Version
Write-Step "MSIX のバージョン: $MsixVersion"

$ManifestTemplate = Join-Path $RepoRoot 'packaging/msix/AppxManifest.xml'
Assert-FileExists -Path $ManifestTemplate -Description 'パッケージマニフェスト'
$ManifestText = Get-Content $ManifestTemplate -Raw
$ManifestXml = [xml]$ManifestText
$ExecutableName = [string]$ManifestXml.Package.Applications.Application.Executable
if (-not $ExecutableName) {
    throw 'マニフェストの Application@Executable が空です。'
}
$IdentityName = [string]$ManifestXml.Package.Identity.Name
$IdentityPublisher = [string]$ManifestXml.Package.Identity.Publisher
Write-Step "Identity: $IdentityName ($IdentityPublisher)"

if (-not $SkipBuild) {
    Write-Step 'tauri build を実行します'
    Push-Location $RepoRoot
    try {
        npm run tauri build -- --config $BundleConfig
        if ($LASTEXITCODE -ne 0) {
            throw "tauri build が失敗しました (exit $LASTEXITCODE)"
        }
    }
    finally {
        Pop-Location
    }
}

$ReleaseDir = Join-Path $RepoRoot 'target/release'
$ExecutablePath = Join-Path $ReleaseDir $ExecutableName
Assert-FileExists -Path $ExecutablePath -Description "実行ファイル（マニフェストの Application@Executable=$ExecutableName）"

$StageRoot = Resolve-RepoPath $StageDir
if (Test-Path $StageRoot) {
    Remove-Item -Recurse -Force $StageRoot
}
$StageAssets = Join-Path $StageRoot 'Assets'
New-Item -ItemType Directory -Path $StageAssets -Force | Out-Null

Write-Step 'ペイロードを組み立てます'
Copy-Item -Path $ExecutablePath -Destination $StageRoot
Write-Host "    $ExecutableName"

$BinariesRoot = Resolve-RepoPath $BinariesDir
foreach ($Tool in @('ffmpeg.exe', 'ffprobe.exe')) {
    $ToolPath = Join-Path $BinariesRoot $Tool
    Assert-FileExists -Path $ToolPath -Description "同梱 FFmpeg の $Tool"
    Copy-Item -Path $ToolPath -Destination $StageRoot
    Write-Host "    $Tool"
}

$Dlls = @(Get-ChildItem -Path $BinariesRoot -Filter '*.dll' -File)
if ($Dlls.Count -lt $MinimumDllCount) {
    throw "同梱 FFmpeg の DLL が $($Dlls.Count) 個しかありません（最低 $MinimumDllCount 個）。src-tauri/binaries を確認してください。"
}
foreach ($Dll in $Dlls) {
    Copy-Item -Path $Dll.FullName -Destination $StageRoot
}
Write-Host "    DLL $($Dlls.Count) 個"

foreach ($License in $RequiredLicenses) {
    $LicensePath = Join-Path $RepoRoot $License
    Assert-FileExists -Path $LicensePath -Description "ライセンス $License"
    Copy-Item -Path $LicensePath -Destination $StageRoot
    Write-Host "    $License"
}

$AssetsSource = Join-Path $RepoRoot 'packaging/msix/assets'
foreach ($Asset in $RequiredAssets.Keys) {
    $AssetPath = Join-Path $AssetsSource $Asset
    Assert-FileExists -Path $AssetPath -Description "MSIX のロゴ $Asset"
    $Size = Get-PngSize -Path $AssetPath
    $Expected = $RequiredAssets[$Asset]
    if ($Size[0] -ne $Expected[0] -or $Size[1] -ne $Expected[1]) {
        throw "ロゴの寸法が想定と違います: $Asset は $($Expected[0])x$($Expected[1]) のはずが $($Size[0])x$($Size[1]) です。"
    }
    Copy-Item -Path $AssetPath -Destination (Join-Path $StageAssets $Asset)
}
foreach ($TargetSizeLogo in Get-ChildItem -Path $AssetsSource -Filter 'Square44x44Logo.targetsize-*.png' -File) {
    Copy-Item -Path $TargetSizeLogo.FullName -Destination $StageAssets
}

$ResolvedManifest = $ManifestText.Replace('@VERSION@', $MsixVersion)
if ($ResolvedManifest -match '@[A-Z_]+@') {
    throw 'マニフェストに未置換のトークンが残っています。'
}
$ResolvedXml = [xml]$ResolvedManifest
if ([string]$ResolvedXml.Package.Identity.Version -ne $MsixVersion) {
    throw "差し替え後のバージョンが想定と違います: $($ResolvedXml.Package.Identity.Version)"
}
$DeclaredCapabilities = @($ResolvedXml.Package.Capabilities.ChildNodes | Where-Object { $_.NodeType -eq 'Element' })
if ($DeclaredCapabilities.Count -ne 1 -or $DeclaredCapabilities[0].Name -ne 'runFullTrust') {
    throw "宣言する capability は runFullTrust だけにしてください（現在: $($DeclaredCapabilities.Name -join ', ')）。"
}
$ManifestOut = Join-Path $StageRoot 'AppxManifest.xml'
[System.IO.File]::WriteAllText($ManifestOut, $ResolvedManifest, (New-Object System.Text.UTF8Encoding($false)))

$StagedFiles = @(Get-ChildItem -Path $StageRoot -Recurse -File)
$StagedDlls = @($StagedFiles | Where-Object { $_.Extension -eq '.dll' })
Write-Step "レイアウト: $($StagedFiles.Count) ファイル（DLL $($StagedDlls.Count) 個）"

$MakeAppx = Get-SdkTool -Name 'makeappx'
Write-Step "MakeAppx: $MakeAppx"

$OutRoot = Resolve-RepoPath $OutDir
New-Item -ItemType Directory -Path $OutRoot -Force | Out-Null
$OutFile = Join-Path $OutRoot "AME-Compression_${MsixVersion}_${Architecture}.msix"
if (Test-Path $OutFile) {
    Remove-Item -Force $OutFile
}

& $MakeAppx pack /o /d $StageRoot /p $OutFile
if ($LASTEXITCODE -ne 0) {
    throw "MakeAppx が失敗しました (exit $LASTEXITCODE)"
}

$UnpackDir = Join-Path $OutRoot 'unpacked'
if (Test-Path $UnpackDir) {
    Remove-Item -Recurse -Force $UnpackDir
}
& $MakeAppx unpack /o /p $OutFile /d $UnpackDir
if ($LASTEXITCODE -ne 0) {
    throw "MakeAppx unpack が失敗しました (exit $LASTEXITCODE)"
}

$Packed = @(Get-ChildItem -Path $UnpackDir -Recurse -File)
foreach ($Required in @($ExecutableName, 'ffmpeg.exe', 'ffprobe.exe', 'AppxManifest.xml') + $RequiredLicenses) {
    if (-not ($Packed | Where-Object { $_.Name -eq $Required })) {
        throw "パッケージに $Required が入っていません。"
    }
}
$PackedDlls = @($Packed | Where-Object { $_.Extension -eq '.dll' })
if ($PackedDlls.Count -lt $MinimumDllCount) {
    throw "パッケージ内の DLL が $($PackedDlls.Count) 個しかありません（最低 $MinimumDllCount 個）。"
}

Write-Step "生成: $OutFile ($([math]::Round((Get-Item $OutFile).Length / 1MB, 2)) MiB)"
Write-Host 'パッケージの中身:'
foreach ($Entry in ($Packed | Sort-Object FullName)) {
    $Relative = $Entry.FullName.Substring($UnpackDir.Length + 1)
    Write-Host ("    {0,-48} {1,10:N0}" -f $Relative, $Entry.Length)
}

$SignedFile = $OutFile
$SigningRequested = $CertThumbprint -or $CertPath
if ($SigningRequested) {
    $SignedFile = Join-Path $OutRoot "AME-Compression_${MsixVersion}_${Architecture}_signed.msix"
    Copy-Item -Path $OutFile -Destination $SignedFile -Force
    $SignTool = Get-SdkTool -Name 'signtool'
    Write-Step "署名: $SignTool"

    $Thumbprint = $CertThumbprint
    $ImportedCertificate = $null
    try {
        if ($CertPath) {
            # PFX はユーザーの証明書ストアへ取り込み、signtool には拇印だけを渡す。
            # パスワードを signtool のコマンドライン引数（他のプロセスから見える）へ
            # 載せないための措置。
            $ResolvedCertPath = Resolve-RepoPath $CertPath
            Assert-FileExists -Path $ResolvedCertPath -Description '署名用の PFX'
            if (-not $CertPassword) {
                $CertPassword = $env:MSIX_CERT_PASSWORD
            }
            if (-not $CertPassword) {
                throw 'PFX で署名するには -CertPassword か環境変数 MSIX_CERT_PASSWORD が必要です。'
            }
            $SecurePassword = ConvertTo-SecureString -String $CertPassword -AsPlainText -Force
            $ImportedCertificate = Import-PfxCertificate -FilePath $ResolvedCertPath -CertStoreLocation Cert:\CurrentUser\My -Password $SecurePassword
            $Thumbprint = $ImportedCertificate.Thumbprint
            Write-Step "PFX を証明書ストアへ取り込みました: $Thumbprint"
        }

        & $SignTool sign /fd SHA256 /sha1 $Thumbprint $SignedFile
        if ($LASTEXITCODE -ne 0) {
            throw "署名に失敗しました (exit $LASTEXITCODE)"
        }

        $Signature = Get-AuthenticodeSignature -FilePath $SignedFile
        if ($Signature.Status -eq 'Valid') {
            Write-Step "署名の状態: Valid / $($Signature.SignerCertificate.Subject)"
        }
        elseif ($Signature.Status -eq 'NotSigned' -or $Signature.Status -eq 'HashMismatch') {
            throw "署名が付いていません（状態: $($Signature.Status)）。"
        }
        else {
            Write-Warning "署名は付いていますが、証明書が信頼されていません（状態: $($Signature.Status)）。.cer を信頼ストアへ入れると Valid になります。"
        }
    }
    finally {
        # 取り込んだ PFX は秘密鍵ごと残さない。
        if ($ImportedCertificate) {
            Remove-Item -Path "Cert:\CurrentUser\My\$($ImportedCertificate.Thumbprint)" -Force
            Write-Step '取り込んだ PFX を証明書ストアから削除しました'
        }
    }
    Write-Step "署名済み: $SignedFile"
}

foreach ($Output in @($OutFile, $SignedFile) | Select-Object -Unique) {
    $Hash = Get-FileHash -Path $Output -Algorithm SHA256
    Write-Host ("SHA256 {0}  {1}" -f $Hash.Hash.ToLowerInvariant(), (Split-Path -Leaf $Output))
}

Write-Step '完了'
