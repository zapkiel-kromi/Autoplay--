param(
    [string]$GithubPrefix = "",
    [string]$NcnnVersion = "20261020",
    [string]$LuaLsVersion = "3.19.4",
    [string]$ScrcpyVersion = "3.3.1",
    [switch]$Force
)

$ErrorActionPreference = "Stop"
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$RepoRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$AndroidTp = Join-Path $RepoRoot "Android\third_party"
$IdeTp = Join-Path $RepoRoot "AutoPlayIde\third_party"
$CacheDir = Join-Path $RepoRoot ".deps-cache"
New-Item -ItemType Directory -Force -Path $AndroidTp, $IdeTp, $CacheDir | Out-Null

function Format-GithubUrl([string]$url) {
    if ($GithubPrefix) {
        $pfx = $GithubPrefix.TrimEnd('/') + '/'
        return $pfx + $url
    }
    return $url
}

function Download-File([string]$url, [string]$outFile) {
    $finalUrl = Format-GithubUrl $url
    Write-Host "  -> 下载: $finalUrl" -ForegroundColor DarkCyan
    $curl = Get-Command curl.exe -ErrorAction SilentlyContinue
    if ($curl) {
        & $curl.Source -fL --retry 3 --connect-timeout 20 -o $outFile $finalUrl
        if ($LASTEXITCODE -ne 0) { throw "下载失败: $finalUrl" }
    } else {
        Invoke-WebRequest -Uri $finalUrl -OutFile $outFile -UseBasicParsing
    }
}

# 1. LuaJIT v2.1 源码 -> Android/third_party/luajit
$luaJitDir = Join-Path $AndroidTp "luajit"
if ($Force -or -not (Test-Path (Join-Path $luaJitDir "src\Makefile"))) {
    Write-Host "=== [1/4] 拉取 LuaJIT v2.1 源码 ===" -ForegroundColor Cyan
    if (Test-Path $luaJitDir) { Remove-Item -Recurse -Force $luaJitDir }
    $git = Get-Command git -ErrorAction SilentlyContinue
    if ($git) {
        $repoUrl = Format-GithubUrl "https://github.com/LuaJIT/LuaJIT.git"
        & $git.Source clone --depth 1 --branch v2.1 $repoUrl $luaJitDir
        if ($LASTEXITCODE -ne 0) { throw "git clone LuaJIT 失败" }
    } else {
        $zip = Join-Path $CacheDir "luajit-v2.1.zip"
        Download-File "https://github.com/LuaJIT/LuaJIT/archive/refs/heads/v2.1.zip" $zip
        $tmp = Join-Path $CacheDir "luajit_extract"
        if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
        Expand-Archive -Path $zip -DestinationPath $tmp -Force
        $inner = Get-ChildItem $tmp -Directory | Select-Object -First 1
        Move-Item $inner.FullName $luaJitDir
    }
} else {
    Write-Host "=== [1/4] 已存在 Android/third_party/luajit，跳过 ===" -ForegroundColor DarkGray
}

# 2. Tencent NCNN Android Shared SDK -> Android/third_party/ncnn-android-shared
$ncnnDir = Join-Path $AndroidTp "ncnn-android-shared"
if ($Force -or -not (Test-Path (Join-Path $ncnnDir "arm64-v8a\lib\libncnn.so"))) {
    Write-Host "=== [2/4] 下载 NCNN Android Shared SDK ($NcnnVersion) ===" -ForegroundColor Cyan
    $zip = Join-Path $CacheDir "ncnn-$NcnnVersion-android-shared.zip"
    if ($Force -or -not (Test-Path $zip)) {
        Download-File "https://github.com/Tencent/ncnn/releases/download/$NcnnVersion/ncnn-$NcnnVersion-android-shared.zip" $zip
    }
    if (Test-Path $ncnnDir) { Remove-Item -Recurse -Force $ncnnDir }
    $tmp = Join-Path $CacheDir "ncnn_extract"
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    $inner = Get-ChildItem $tmp -Directory | Where-Object { Test-Path (Join-Path $_.FullName "arm64-v8a") } | Select-Object -First 1
    if ($inner) {
        Move-Item $inner.FullName $ncnnDir
    } else {
        Move-Item $tmp $ncnnDir
    }
} else {
    Write-Host "=== [2/4] 已存在 Android/third_party/ncnn-android-shared，跳过 ===" -ForegroundColor DarkGray
}

# 3. Lua Language Server -> AutoPlayIde/third_party/lua-ls
$luaLsDir = Join-Path $IdeTp "lua-ls"
if ($Force -or -not (Test-Path (Join-Path $luaLsDir "bin\lua-language-server.exe"))) {
    Write-Host "=== [3/4] 下载 Lua Language Server ($LuaLsVersion win32-x64) ===" -ForegroundColor Cyan
    $zip = Join-Path $CacheDir "lua-language-server-$LuaLsVersion-win32-x64.zip"
    if ($Force -or -not (Test-Path $zip)) {
        Download-File "https://github.com/LuaLS/lua-language-server/releases/download/$LuaLsVersion/lua-language-server-$LuaLsVersion-win32-x64.zip" $zip
    }
    if (Test-Path $luaLsDir) { Remove-Item -Recurse -Force $luaLsDir }
    New-Item -ItemType Directory -Force -Path $luaLsDir | Out-Null
    Expand-Archive -Path $zip -DestinationPath $luaLsDir -Force
} else {
    Write-Host "=== [3/4] 已存在 AutoPlayIde/third_party/lua-ls，跳过 ===" -ForegroundColor DarkGray
}

# 4. scrcpy (含 adb.exe) -> AutoPlayIde/third_party/scrcpy
$scrcpyDir = Join-Path $IdeTp "scrcpy"
if ($Force -or -not (Test-Path (Join-Path $scrcpyDir "scrcpy.exe"))) {
    Write-Host "=== [4/4] 下载 scrcpy ($ScrcpyVersion win64) ===" -ForegroundColor Cyan
    $zip = Join-Path $CacheDir "scrcpy-win64-v$ScrcpyVersion.zip"
    if ($Force -or -not (Test-Path $zip)) {
        Download-File "https://github.com/Genymobile/scrcpy/releases/download/v$ScrcpyVersion/scrcpy-win64-v$ScrcpyVersion.zip" $zip
    }
    if (Test-Path $scrcpyDir) { Remove-Item -Recurse -Force $scrcpyDir }
    $tmp = Join-Path $CacheDir "scrcpy_extract"
    if (Test-Path $tmp) { Remove-Item -Recurse -Force $tmp }
    Expand-Archive -Path $zip -DestinationPath $tmp -Force
    $inner = Get-ChildItem $tmp -Directory | Where-Object { Test-Path (Join-Path $_.FullName "scrcpy.exe") } | Select-Object -First 1
    if ($inner) {
        Move-Item $inner.FullName $scrcpyDir
    } else {
        Move-Item $tmp $scrcpyDir
    }
} else {
    Write-Host "=== [4/4] 已存在 AutoPlayIde/third_party/scrcpy，跳过 ===" -ForegroundColor DarkGray
}

Write-Host "=== 第三方构建依赖检查与拉取完成！ ===" -ForegroundColor Green
