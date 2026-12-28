param(
    [switch]$Rebuild,
    [switch]$DebugMode
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

$ProjectRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)   # = <repo>\AutoPlayIde
$RepoRoot = Split-Path -Parent $ProjectRoot
$IdeDir = $ProjectRoot
$DistExe = Join-Path $RepoRoot "dist\AutoPlay-IDE\autoplay-ide.exe"
$ReleaseExe = Join-Path $IdeDir "target\release\autoplay-ide.exe"

# 确保 64 位 MinGW 工具链优先（若本机安装有 MSYS2）
foreach ($cand in @($env:MSYS2_ROOT, "C:\msys64", "D:\msys64")) {
    if ($cand -and (Test-Path (Join-Path $cand "mingw64\bin"))) {
        $env:PATH = "$(Join-Path $cand 'mingw64\bin');" + $env:PATH
        break
    }
}

if ($DebugMode) {
    Set-Location $IdeDir
    & cargo run
    exit $LASTEXITCODE
}

if ($Rebuild -or -not (Test-Path $DistExe)) {
    Write-Host "[IDE] 正在编译纯 Rust 原生 AutoPlay IDE (release)..." -ForegroundColor Cyan
    Set-Location $IdeDir
    & cargo build --release
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    New-Item -ItemType Directory -Force -Path (Split-Path $DistExe) | Out-Null
    Copy-Item -Path $ReleaseExe -Destination $DistExe -Force
    & icacls $DistExe /setintegritylevel M 2>$null | Out-Null
    & icacls $ReleaseExe /setintegritylevel M 2>$null | Out-Null
}

Write-Host "[IDE] 启动纯 Rust 原生 AutoPlay IDE: $DistExe" -ForegroundColor Green
Start-Process -FilePath $DistExe -WorkingDirectory $RepoRoot
exit 0
