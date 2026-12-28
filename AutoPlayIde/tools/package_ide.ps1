param(
    [string]$OutputDir = "",
    [string]$ZipPath = "",
    [string]$SdkRoot = "",
    [string]$NdkRoot = "",
    [string]$ScrcpyDir = "",
    [string]$MsysRoot = "",
    [switch]$SkipBuildIde,
    [switch]$SkipZip
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)   # = <repo>\AutoPlayIde
$RepoRoot = Split-Path -Parent $ProjectRoot
$AndroidRoot = Join-Path $RepoRoot "Android"
$IdeSrcDir = $ProjectRoot

if (-not $OutputDir) {
    $OutputDir = Join-Path $RepoRoot "dist\AutoPlay-IDE"
}
if (-not $ZipPath) {
    $ZipPath = Join-Path (Split-Path -Parent $OutputDir) "AutoPlay-IDE-win64.zip"
}

# ==================== 1. 自动探测 SDK / NDK / scrcpy / MSYS2 ====================
if (-not $SdkRoot) {
    foreach ($cand in @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, "$env:LOCALAPPDATA\Android\Sdk")) {
        if ($cand -and (Test-Path (Join-Path $cand "build-tools"))) {
            $SdkRoot = $cand
            break
        }
    }
}

if (-not $NdkRoot) {
    foreach ($cand in @($env:ANDROID_NDK_HOME, $env:ANDROID_NDK_ROOT, $env:NDK_HOME)) {
        if ($cand -and (Test-Path (Join-Path $cand "toolchains\llvm\prebuilt\windows-x86_64\bin\clang++.exe"))) {
            $NdkRoot = $cand
            break
        }
    }
}
if (-not $NdkRoot -and $SdkRoot -and (Test-Path (Join-Path $SdkRoot "ndk"))) {
    $ver = Get-ChildItem (Join-Path $SdkRoot "ndk") -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if ($ver -and (Test-Path (Join-Path $ver.FullName "toolchains\llvm\prebuilt\windows-x86_64\bin\clang++.exe"))) {
        $NdkRoot = $ver.FullName
    }
}

if (-not $ScrcpyDir) {
    $localScrcpy = Join-Path $ProjectRoot "third_party\scrcpy"
    if (Test-Path (Join-Path $localScrcpy "scrcpy.exe")) {
        $ScrcpyDir = $localScrcpy
    } else {
        $scCmd = Get-Command scrcpy -ErrorAction SilentlyContinue
        if ($scCmd) {
            $ScrcpyDir = Split-Path -Parent $scCmd.Source
        }
    }
}

if (-not $MsysRoot) {
    foreach ($cand in @($env:MSYS2_ROOT, "C:\msys64", "D:\msys64")) {
        if ($cand -and (Test-Path (Join-Path $cand "mingw64\bin"))) {
            $MsysRoot = $cand
            break
        }
    }
}

# ==================== 2. 编译 Release 版 AutoPlay Studio IDE ====================
if (-not $SkipBuildIde) {
    Write-Host "=== [1/4] 编译 Release 版 AutoPlay Studio IDE ===" -ForegroundColor Cyan
    if ($MsysRoot -and (Test-Path (Join-Path $MsysRoot "mingw64\bin"))) {
        $env:PATH = "$(Join-Path $MsysRoot 'mingw64\bin');$env:PATH"
    }
    Push-Location $IdeSrcDir
    cargo build --release
    if ($LASTEXITCODE -ne 0) { Pop-Location; throw "Cargo 编译 IDE 失败" }
    Pop-Location
}

$IdeExeSrc = Join-Path $IdeSrcDir "target\release\autoplay-ide.exe"
if (-not (Test-Path $IdeExeSrc)) { throw "未找到编译产物: $IdeExeSrc" }

Write-Host "=== [2/4] 组装开箱即用一体化目录: $OutputDir ===" -ForegroundColor Cyan
Get-Process -Name "autoplay-ide","lua-language-server","scrcpy" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400

if (Test-Path $OutputDir) { Remove-Item -Recurse -Force $OutputDir }
New-Item -ItemType Directory -Force -Path `
    $OutputDir,
    (Join-Path $OutputDir "config"),
    (Join-Path $OutputDir "docs"),
    (Join-Path $OutputDir "projects"),
    (Join-Path $OutputDir "runtime\dex"),
    (Join-Path $OutputDir "runtime\models\ppocr"),
    (Join-Path $OutputDir "tools\scrcpy"),
    (Join-Path $OutputDir "tools\lua-ls") | Out-Null

# 1. 主程序 autoplay-ide.exe（打 Medium 完整性标记）
Copy-Item $IdeExeSrc (Join-Path $OutputDir "autoplay-ide.exe") -Force
& icacls (Join-Path $OutputDir "autoplay-ide.exe") /setintegritylevel M 2>$null | Out-Null

# 2. 全 4 Android 架构核心运行模块（autoplay + libautoplay.so + libncnn.so + libc++_shared.so + libluajit.so + 7 个子库）
foreach ($abi in @("arm64-v8a", "armeabi-v7a", "x86_64", "x86")) {
    $srcAbi = Join-Path $AndroidRoot "dist\$abi"
    if (Test-Path $srcAbi) {
        $dstAbi = Join-Path $OutputDir "runtime\$abi"
        New-Item -ItemType Directory -Force -Path $dstAbi | Out-Null
        Copy-Item (Join-Path $srcAbi "*") $dstAbi -Force
    }
}

# 3. DEX 引擎与 Android 15+ UIHost APK
$srcDexDir = Join-Path $AndroidRoot "dist\dex"
if (-not (Test-Path (Join-Path $srcDexDir "autoplay.dex"))) {
    throw "未找到 Android 构建产物 $srcDexDir\autoplay.dex，请先运行 Android\tools\build_all.ps1"
}
Copy-Item (Join-Path $srcDexDir "*") (Join-Path $OutputDir "runtime\dex") -Force

# 4. 外置 PP-OCRv5 / PP-OCRv6 轻量推理模型
$srcModels = Join-Path $AndroidRoot "dist\models\ppocr"
if (-not (Test-Path $srcModels)) { $srcModels = Join-Path $AndroidRoot "assets\ppocr" }
if (Test-Path $srcModels) {
    Copy-Item (Join-Path $srcModels "*") (Join-Path $OutputDir "runtime\models\ppocr") -Recurse -Force
}

# 5. 内置完整 scrcpy + adb 工具套件
if (-not $ScrcpyDir -or -not (Test-Path (Join-Path $ScrcpyDir "scrcpy.exe"))) {
    throw "未找到 scrcpy 目录（期望位于 AutoPlayIde\third_party\scrcpy，请先运行 scripts\fetch_deps.ps1 或通过 -ScrcpyDir 指定）"
}
Copy-Item (Join-Path $ScrcpyDir "*") (Join-Path $OutputDir "tools\scrcpy") -Recurse -Force

# 6. 内置完整官方 Lua Language Server (win32-x64)
$srcLuaLs = Join-Path $ProjectRoot "third_party\lua-ls"
if (-not (Test-Path (Join-Path $srcLuaLs "bin\lua-language-server.exe"))) {
    throw "未找到 lua-language-server 目录: $srcLuaLs（请先运行 scripts\fetch_deps.ps1）"
}
Copy-Item (Join-Path $srcLuaLs "*") (Join-Path $OutputDir "tools\lua-ls") -Recurse -Force

# 6.5 内置 32/64 位 LuaJIT 字节码编译器
$srcLuaJitHost = Join-Path $AndroidRoot "third_party\luajit-prebuilt\host"
if (Test-Path $srcLuaJitHost) {
    $dstLuaJitHost = Join-Path $OutputDir "tools\luajit-host"
    New-Item -ItemType Directory -Force -Path $dstLuaJitHost | Out-Null
    Copy-Item (Join-Path $srcLuaJitHost "*") $dstLuaJitHost -Recurse -Force
    foreach ($ljExe in @("luajit-32.exe", "luajit-64.exe")) {
        $p = Join-Path $dstLuaJitHost $ljExe
        if (Test-Path $p) { & icacls $p /setintegritylevel M 2>$null | Out-Null }
    }
}

# 6.6 内置离线 APK 打包工具套件（aapt2 + zipalign + apksigner.jar + classes.dex + android-res.jar + keystore）
$srcAppApk = Join-Path $AndroidRoot "dist\app-apk"
$dstApkTools = Join-Path $OutputDir "tools\apk-tools"
if (Test-Path (Join-Path $srcAppApk "classes.dex")) {
    New-Item -ItemType Directory -Force -Path $dstApkTools | Out-Null
    Copy-Item (Join-Path $srcAppApk "*") $dstApkTools -Force
    if ($SdkRoot -and (Test-Path (Join-Path $SdkRoot "build-tools"))) {
        $btDir = Get-ChildItem -Path (Join-Path $SdkRoot "build-tools") -Directory | Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
        foreach ($tf in @("aapt2.exe", "zipalign.exe")) {
            $srcF = Join-Path $btDir $tf
            if (Test-Path $srcF) {
                $dstF = Join-Path $dstApkTools $tf
                Copy-Item $srcF $dstF -Force
                & icacls $dstF /setintegritylevel M 2>$null | Out-Null
            }
        }
        $signerJar = Join-Path $btDir "lib\apksigner.jar"
        if (Test-Path $signerJar) {
            Copy-Item $signerJar (Join-Path $dstApkTools "apksigner.jar") -Force
        }
    }
}

# 6.7 同步统一后端头文件 (include/autoplay.h) 与单文件极简 Lua 代理 (lua-sdk/autoplay.lua)
$srcInc = Join-Path $AndroidRoot "dist\include"
if (Test-Path $srcInc) {
    $dstInc = Join-Path $OutputDir "runtime\include"
    New-Item -ItemType Directory -Force -Path $dstInc | Out-Null
    Copy-Item (Join-Path $srcInc "*") $dstInc -Force
}
$srcLuaSdk = Join-Path $AndroidRoot "dist\lua-sdk"
if (Test-Path $srcLuaSdk) {
    $dstLuaSdk = Join-Path $OutputDir "runtime\lua-sdk"
    New-Item -ItemType Directory -Force -Path $dstLuaSdk | Out-Null
    Copy-Item (Join-Path $srcLuaSdk "*.lua") $dstLuaSdk -Force
}

# 6.8 同步外部可编辑 API 配置文件 (config/api.json)
$srcCfg = Join-Path $ProjectRoot "config\api.json"
if (Test-Path $srcCfg) {
    Copy-Item $srcCfg (Join-Path $OutputDir "config\api.json") -Force
}

# 6.9 同步零虚拟机 AOT C++20 微运行时 (runtime/aot-runtime/)
$srcAotRt = Join-Path $AndroidRoot "runtime\aot-runtime"
if (Test-Path (Join-Path $srcAotRt "ap_aot_runtime.hpp")) {
    $dstAotRt = Join-Path $OutputDir "runtime\aot-runtime"
    New-Item -ItemType Directory -Force -Path $dstAotRt | Out-Null
    Copy-Item (Join-Path $srcAotRt "*") $dstAotRt -Force
}

# 6.10 裁剪内置便携版 Android NDK Clang++ 交叉编译器（支持全 4 架构零虚拟机 AOT 离线编译）
$ndkPrebuilt = if ($NdkRoot) { Join-Path $NdkRoot "toolchains\llvm\prebuilt\windows-x86_64" } else { "" }
if ($ndkPrebuilt -and (Test-Path (Join-Path $ndkPrebuilt "bin\clang++.exe"))) {
    Write-Host "  -> 正在裁剪内置便携版 NDK Clang++ (4 架构 API 24)..." -ForegroundColor DarkCyan
    $dstNdk = Join-Path $OutputDir "tools\ndk-clang"
    New-Item -ItemType Directory -Force -Path (Join-Path $dstNdk "bin") | Out-Null
    foreach ($bf in @("clang++.exe", "ld.lld.exe", "libwinpthread-1.dll", "libxml2.dll")) {
        $srcB = Join-Path $ndkPrebuilt "bin\$bf"
        if (Test-Path $srcB) {
            $dstB = Join-Path $dstNdk "bin\$bf"
            Copy-Item $srcB $dstB -Force
            if ($bf.EndsWith(".exe")) { & icacls $dstB /setintegritylevel M 2>$null | Out-Null }
        }
    }
    $clangVer = (Get-ChildItem (Join-Path $ndkPrebuilt "lib\clang") -Directory | Select-Object -First 1).Name
    $srcClangInc = Join-Path $ndkPrebuilt "lib\clang\$clangVer\include"
    $dstClangInc = Join-Path $dstNdk "lib\clang\$clangVer\include"
    New-Item -ItemType Directory -Force -Path $dstClangInc | Out-Null
    Copy-Item (Join-Path $srcClangInc "*") $dstClangInc -Recurse -Force

    $srcLinuxLib = Join-Path $ndkPrebuilt "lib\clang\$clangVer\lib\linux"
    $dstLinuxLib = Join-Path $dstNdk "lib\clang\$clangVer\lib\linux"
    New-Item -ItemType Directory -Force -Path $dstLinuxLib | Out-Null
    foreach ($archDir in @("aarch64", "arm", "i386", "x86_64")) {
        $sd = Join-Path $srcLinuxLib $archDir
        if (Test-Path $sd) {
            Copy-Item $sd (Join-Path $dstLinuxLib $archDir) -Recurse -Force
        }
    }
    foreach ($rtFile in @("libclang_rt.builtins-aarch64-android.a", "libclang_rt.builtins-arm-android.a", "libclang_rt.builtins-i686-android.a", "libclang_rt.builtins-x86_64-android.a")) {
        $sf = Join-Path $srcLinuxLib $rtFile
        if (Test-Path $sf) { Copy-Item $sf (Join-Path $dstLinuxLib $rtFile) -Force }
    }

    $dstSysInc = Join-Path $dstNdk "sysroot\usr\include"
    New-Item -ItemType Directory -Force -Path $dstSysInc | Out-Null
    Copy-Item (Join-Path $ndkPrebuilt "sysroot\usr\include\*") $dstSysInc -Recurse -Force

    foreach ($triple in @("aarch64-linux-android", "arm-linux-androideabi", "i686-linux-android", "x86_64-linux-android")) {
        $srcTLib = Join-Path $ndkPrebuilt "sysroot\usr\lib\$triple"
        $dstTLib = Join-Path $dstNdk "sysroot\usr\lib\$triple"
        New-Item -ItemType Directory -Force -Path $dstTLib | Out-Null
        foreach ($lf in @("libc++_static.a", "libc++abi.a", "libcompiler_rt-extras.a")) {
            $sf = Join-Path $srcTLib $lf
            if (Test-Path $sf) { Copy-Item $sf (Join-Path $dstTLib $lf) -Force }
        }
        $srcApi24 = Join-Path $srcTLib "24"
        if (Test-Path $srcApi24) {
            Copy-Item $srcApi24 (Join-Path $dstTLib "24") -Recurse -Force
        }
    }
}

# 6.11 内置精简便携 JRE（供 APK V1+V2+V3 离线签名，目标电脑无需安装 Java）
$jlinkExe = $null
$jlinkCmd = Get-Command jlink -ErrorAction SilentlyContinue
if ($jlinkCmd) {
    $jlinkExe = $jlinkCmd.Source
} elseif ($env:JAVA_HOME -and (Test-Path (Join-Path $env:JAVA_HOME "bin\jlink.exe"))) {
    $jlinkExe = Join-Path $env:JAVA_HOME "bin\jlink.exe"
}
if ($jlinkExe) {
    Write-Host "  -> 正在通过 jlink 生成精简便携 JRE (tools/jre)..." -ForegroundColor DarkCyan
    $dstJre = Join-Path $OutputDir "tools\jre"
    if (Test-Path $dstJre) { Remove-Item -Recurse -Force $dstJre }
    & $jlinkExe --add-modules java.base,java.logging,java.xml,jdk.crypto.ec --strip-debug --no-man-pages --no-header-files --compress=zip-6 --output $dstJre
    if ($LASTEXITCODE -eq 0 -and (Test-Path (Join-Path $dstJre "bin\java.exe"))) {
        & icacls (Join-Path $dstJre "bin\java.exe") /setintegritylevel M 2>$null | Out-Null
    }
}

# 6.12 内置纯净示例项目
$srcExamples = Join-Path $RepoRoot "examples"
if (Test-Path $srcExamples) {
    Copy-Item (Join-Path $srcExamples "*") (Join-Path $OutputDir "projects") -Recurse -Force
}

# 7. 文档与便捷启动脚本
Copy-Item (Join-Path $ProjectRoot "docs\USAGE.md") (Join-Path $OutputDir "docs\USAGE.md") -Force

$batContent = "@echo off`r`nstart `"`" `"%~dp0autoplay-ide.exe`"`r`n"
[System.IO.File]::WriteAllText((Join-Path $OutputDir "启动AutoPlay-IDE.bat"), $batContent, [System.Text.Encoding]::ASCII)

$readme = @"
AutoPlay Studio IDE — 开箱即用便携集成开发环境
======================================================

【直接启动】
双击 autoplay-ide.exe 或 启动AutoPlay-IDE.bat 即可运行。
已完整内置 ADB、scrcpy、Lua 语言服务器、LuaJIT 编译器、Android NDK Clang++ 交叉编译器（4 架构零虚拟机 AOT 离线编译）、APK 打包工具套件与精简 JRE，解压即可使用，无需额外配置环境！

【目录结构】
- autoplay-ide.exe         主程序（纯 Rust GPU 渲染，同时支持 --mcp 外部 AI Agent 接入）
- config/api.json          平台 API 配置文件（支持外部热重载编辑）
- projects/                示例脚本项目目录（默认内置隐私黑屏透视镜像示例）
- runtime/                 Android 四架构引擎 (arm64-v8a / armeabi-v7a / x86_64 / x86)
                           含 autoplay、libautoplay.so、libncnn.so、libc++_shared.so、libluajit.so、7 个扩展 .so、autoplay.dex、UIHost APK、PP-OCRv5/v6 模型与 aot-runtime
- tools/ndk-clang/         内置裁剪版 Android NDK Clang++（4 架构零虚拟机原生 AOT 离线编译）
- tools/apk-tools/         内置离线 APK 打包签名套件 (aapt2 / zipalign / apksigner / classes.dex / android-res.jar)
- tools/jre/               内置精简便携 JRE（离线 APK 签名，无需本机安装 Java）
- tools/scrcpy/            内置 scrcpy 3.3.1 实时投屏与 adb.exe
- tools/lua-ls/            内置官方 Lua Language Server 3.19.4
- tools/luajit-host/       内置 32/64 位 LuaJIT 字节码编译器
- docs/USAGE.md            完整平台 API 使用手册
"@
[System.IO.File]::WriteAllText((Join-Path $OutputDir "README_开箱即用说明.txt"), $readme, (New-Object System.Text.UTF8Encoding($false)))

Write-Host "=== [3/4] 校验一体化目录体积 ===" -ForegroundColor Cyan
$totalBytes = (Get-ChildItem -Recurse $OutputDir -File | Measure-Object -Property Length -Sum).Sum
Write-Host ("  成品目录: {0}" -f $OutputDir) -ForegroundColor Green
Write-Host ("  目录总大小: {0:N2} MB ({1:N0} bytes)" -f ($totalBytes / 1MB), $totalBytes)

if (-not $SkipZip) {
    Write-Host "=== [4/4] 压缩打包为 $ZipPath ===" -ForegroundColor Cyan
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Compress-Archive -Path $OutputDir -DestinationPath $ZipPath -CompressionLevel Optimal
    $zipLen = (Get-Item $ZipPath).Length
    Write-Host ("  ZIP 打包完成: {0} ({1:N2} MB)" -f $ZipPath, ($zipLen / 1MB)) -ForegroundColor Green
}
