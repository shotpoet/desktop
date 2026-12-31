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

bash (Join-Path $root 'packaging/onnx/fetch.sh') windows-x64 | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'ONNX Runtime 准备失败' }
$onnx = Join-Path $root 'packaging\onnx\out\windows-x64'

if (-not $env:SKIP_BUILD) {
  $env:FFMPEG_DIR = $ffmpeg
  $env:ORT_LIB_LOCATION = Join-Path $onnx 'lib'
  $env:ORT_PREFER_DYNAMIC_LINK = '1'
  # `ort-sys` 把动态库链接到这两个目录，目录须先存在
  New-Item -ItemType Directory -Force (Join-Path $root 'target\release\build\examples'), (Join-Path $root 'target\release\build\deps') | Out-Null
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
Copy-Item (Join-Path $onnx 'lib\onnxruntime.dll') $stage

# Visual C++ 运行库取自 Visual Studio 的可再发行目录
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath
$crt = Get-ChildItem "$vs\VC\Redist\MSVC\*\x64\Microsoft.VC14*.CRT" -Directory | Sort-Object FullName -Descending | Select-Object -First 1
if (-not $crt) { throw '找不到 Visual C++ 可再发行目录' }
Copy-Item (Join-Path $crt.FullName 'msvcp140*.dll'), (Join-Path $crt.FullName 'vcruntime140*.dll') $stage

Remove-Item (Join-Path $stage 'ffplay.exe') -ErrorAction SilentlyContinue
$licenses = Join-Path $stage 'licenses'
New-Item -ItemType Directory -Force $licenses | Out-Null
Copy-Item (Join-Path $root 'LICENSE'), (Join-Path $root 'packaging\ffmpeg\NOTICE.md'), (Join-Path $root 'packaging\ffmpeg\LICENSE-LGPL-3.0.txt'), (Join-Path $onnx '*.txt') $licenses
Copy-Item (Join-Path $root 'packaging\engine\NOTICE.md') (Join-Path $licenses 'NOTICE-ENGINE.md')
Copy-Item (Join-Path $root 'packaging\engine\LICENSES-STUDIO.txt') (Join-Path $licenses 'LICENSES-STUDIO.txt')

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
