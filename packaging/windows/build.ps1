# 生成 Windows 安装包：ShotPoet-Setup-<版本>.exe（NSIS，仅 x64）。产物在 packaging/dist/windows-x64/
# 需要：Rust、makensis（choco install nsis）、bash（Git for Windows，用于 fetch.sh）、LLVM（bindgen 的 libclang）
# 环境变量：SKIP_BUILD=1 复用已有的 release 构建；FFMPEG_DIR 指定 ffmpeg 目录（默认 packaging/ffmpeg/out/windows-x64，不存在时调用 fetch.sh 准备）；
#           签名（可选）：WINDOWS_CERT_PFX_BASE64 与 WINDOWS_CERT_PASSWORD，设置后用 signtool 给 shotpoet.exe 与安装程序签名
param()
$ErrorActionPreference = 'Stop'

$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$version = (Select-String -Path (Join-Path $root 'Cargo.toml') -Pattern "^version\s*=\s*'([^']+)'" | Select-Object -First 1).Matches.Groups[1].Value
if (-not $version) { throw '读不到版本号' }

$dist = Join-Path $root 'packaging\dist\windows-x64'
$ffmpeg = if ($env:FFMPEG_DIR) { $env:FFMPEG_DIR } else { Join-Path $root 'packaging\ffmpeg\out\windows-x64' }
if (-not (Test-Path (Join-Path $ffmpeg 'bin\ffmpeg.exe'))) {
  bash (Join-Path $root 'packaging/ffmpeg/fetch.sh') windows-x64 | Out-Null
  if ($LASTEXITCODE -ne 0) { throw 'ffmpeg 准备失败' }
}

if (-not $env:SKIP_BUILD) {
  $env:FFMPEG_DIR = $ffmpeg
  Push-Location $root
  cargo build --release --locked -p shotpoet
  if ($LASTEXITCODE -ne 0) { throw 'cargo build 失败' }
  Pop-Location
}

Remove-Item -Recurse -Force $dist -ErrorAction SilentlyContinue
$stage = Join-Path $dist 'stage'
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item (Join-Path $root 'target\release\shotpoet.exe') $stage
Copy-Item (Join-Path $ffmpeg 'bin\*.exe') $stage
Copy-Item (Join-Path $ffmpeg 'bin\*.dll') $stage
Remove-Item (Join-Path $stage 'ffplay.exe') -ErrorAction SilentlyContinue
$licenses = Join-Path $stage 'licenses'
New-Item -ItemType Directory -Force $licenses | Out-Null
Copy-Item (Join-Path $root 'LICENSE'), (Join-Path $root 'packaging\ffmpeg\NOTICE.md'), (Join-Path $root 'packaging\ffmpeg\LICENSE-LGPL-3.0.txt') $licenses

function Sign($file) {
  if (-not $env:WINDOWS_CERT_PFX_BASE64) { return }
  $pfx = Join-Path $env:RUNNER_TEMP 'codesign.pfx'
  if (-not $env:RUNNER_TEMP) { $pfx = Join-Path $env:TEMP 'codesign.pfx' }
  [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_CERT_PFX_BASE64))
  try {
    signtool sign /f $pfx /p $env:WINDOWS_CERT_PASSWORD /fd sha256 /tr http://timestamp.digicert.com /td sha256 $file
    if ($LASTEXITCODE -ne 0) { throw "签名失败：$file" }
  } finally {
    Remove-Item $pfx -Force -ErrorAction SilentlyContinue
  }
}

Sign (Join-Path $stage 'shotpoet.exe')

$out = Join-Path $dist "ShotPoet-Setup-$version.exe"
makensis /V2 "/DVERSION=$version" "/DSTAGE=$stage" "/DOUTFILE=$out" "/DROOT=$root" (Join-Path $PSScriptRoot 'installer.nsi')
if ($LASTEXITCODE -ne 0) { throw 'makensis 失败' }
Sign $out

Remove-Item -Recurse -Force $stage
Write-Output $dist
Get-ChildItem $dist | ForEach-Object { $_.Name }
