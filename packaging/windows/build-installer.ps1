# 在 Windows 上建置 rexult 的安裝程式（Inno Setup 6）。
# 需要：Rust（msvc 工具鏈）、Inno Setup 6（iscc.exe 在 PATH 或預設安裝位置）。
# 用法：powershell -ExecutionPolicy Bypass -File packaging\windows\build-installer.ps1 [-SkipBuild]
# 輸出：dist\rexult-<版本>-windows-x64-setup.exe
param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
$Root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$Version = (Select-String -Path (Join-Path $Root 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
if (-not $SkipBuild) {
  Push-Location $Root
  cargo build --release -p rexult-game
  if ($LASTEXITCODE -ne 0) { throw 'cargo build 失敗' }
  Pop-Location
}
$Bin = Join-Path $Root 'target\release\rexult-game.exe'
if (-not (Test-Path $Bin)) { throw "找不到 $Bin" }
$Iscc = (Get-Command iscc.exe -ErrorAction SilentlyContinue).Source
if (-not $Iscc) { $Iscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" }
if (-not (Test-Path $Iscc)) { throw '找不到 Inno Setup 6（iscc.exe）' }
New-Item -ItemType Directory -Force (Join-Path $Root 'dist') | Out-Null
& $Iscc "/DAppVersion=$Version" "/DBinPath=$Bin" "/DOutDir=$(Join-Path $Root 'dist')" (Join-Path $PSScriptRoot 'rexult.iss')
if ($LASTEXITCODE -ne 0) { throw 'iscc 失敗' }
Write-Host "已產生：dist\rexult-$Version-windows-x64-setup.exe"
