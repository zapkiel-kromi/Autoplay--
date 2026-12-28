param(
    [string[]]$Abis = @("arm64-v8a", "armeabi-v7a", "x86_64", "x86"),
    [string]$SdkRoot = "",
    [string]$NdkRoot = "",
    [string]$CmakeExe = "",
    [string]$NinjaExe = "",
    [string]$MsysRoot = "",
    [string]$ScrcpyDir = "",
    [string]$OutputDir = "",
    [string]$GithubPrefix = "",
    [int]$ApiLevel = 24,
    [switch]$SkipFetch,
    [switch]$SkipAndroid,
    [switch]$SkipDex,
    [switch]$SkipIde,
    [switch]$SkipZip
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
if (-not $OutputDir) {
    $OutputDir = Join-Path $RepoRoot "dist\AutoPlay-IDE"
}

Write-Host "============================================================" -ForegroundColor Cyan
Write-Host "  AutoPlay 一键全量编译与开箱即用便携包构建脚本" -ForegroundColor Cyan
Write-Host "============================================================" -ForegroundColor Cyan

# ==================== [0/3] 拉取缺失的第三方依赖 ====================
if (-not $SkipFetch) {
    & (Join-Path $RepoRoot "scripts\fetch_deps.ps1") -GithubPrefix $GithubPrefix
    if ($LASTEXITCODE -ne 0) { throw "拉取第三方依赖失败" }
}

# ==================== [1/3] 构建 Android 四架构引擎与 DEX/APK ====================
if (-not $SkipAndroid) {
    Write-Host ""
    Write-Host ">>> [Phase 1/2] 构建 Android 端核心引擎 (DEX + UIHost + AppAPK 模板 + 4 ABI)..." -ForegroundColor Cyan
    $androidArgs = @{
        Abis     = $Abis
        ApiLevel = $ApiLevel
    }
    if ($SdkRoot)  { $androidArgs.SdkRoot  = $SdkRoot }
    if ($NdkRoot)  { $androidArgs.NdkRoot  = $NdkRoot }
    if ($CmakeExe) { $androidArgs.CmakeExe = $CmakeExe }
    if ($NinjaExe) { $androidArgs.NinjaExe = $NinjaExe }
    if ($MsysRoot) { $androidArgs.MsysRoot = $MsysRoot }
    if ($SkipDex)  { $androidArgs.SkipDex  = $true }

    & (Join-Path $RepoRoot "Android\tools\build_all.ps1") @androidArgs
    if ($LASTEXITCODE -ne 0) { throw "Android 引擎构建失败" }
}

# ==================== [2/3] 构建纯 Rust IDE 并组装开箱即用目录 ====================
Write-Host ""
Write-Host ">>> [Phase 2/2] 编译 AutoPlay IDE 并组装开箱即用成品目录..." -ForegroundColor Cyan
$pkgArgs = @{
    OutputDir = $OutputDir
}
if ($SdkRoot)   { $pkgArgs.SdkRoot      = $SdkRoot }
if ($NdkRoot)   { $pkgArgs.NdkRoot      = $NdkRoot }
if ($ScrcpyDir) { $pkgArgs.ScrcpyDir    = $ScrcpyDir }
if ($MsysRoot)  { $pkgArgs.MsysRoot     = $MsysRoot }
if ($SkipIde)   { $pkgArgs.SkipBuildIde = $true }
if ($SkipZip)   { $pkgArgs.SkipZip      = $true }

& (Join-Path $RepoRoot "AutoPlayIde\tools\package_ide.ps1") @pkgArgs
if ($LASTEXITCODE -ne 0) { throw "AutoPlay IDE 打包组装失败" }

Write-Host ""
Write-Host "============================================================" -ForegroundColor Green
Write-Host "  全部编译完成！开箱即用目录已生成：" -ForegroundColor Green
Write-Host "  $OutputDir" -ForegroundColor Yellow
Write-Host "  直接双击 autoplay-ide.exe 或 启动AutoPlay-IDE.bat 即可使用！" -ForegroundColor Green
Write-Host "============================================================" -ForegroundColor Green
