param(
    [string[]]$Abis = @("arm64-v8a", "armeabi-v7a", "x86_64", "x86"),
    [string]$SdkRoot = "",
    [string]$NdkRoot = "",
    [string]$CmakeExe = "",
    [string]$NinjaExe = "",
    [string]$MsysRoot = "",
    [int]$ApiLevel = 24,
    [switch]$SkipDex
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

# ==================== 1. 自动探测 Android SDK / NDK / CMake / Ninja ====================
if (-not $SdkRoot) {
    foreach ($cand in @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, "$env:LOCALAPPDATA\Android\Sdk")) {
        if ($cand -and (Test-Path (Join-Path $cand "platforms")) -and (Test-Path (Join-Path $cand "build-tools"))) {
            $SdkRoot = $cand
            break
        }
    }
}

if (-not $NdkRoot) {
    foreach ($cand in @($env:ANDROID_NDK_HOME, $env:ANDROID_NDK_ROOT, $env:NDK_HOME)) {
        if ($cand -and (Test-Path (Join-Path $cand "build\cmake\android.toolchain.cmake"))) {
            $NdkRoot = $cand
            break
        }
    }
}
if (-not $NdkRoot -and $SdkRoot -and (Test-Path (Join-Path $SdkRoot "ndk"))) {
    $ver = Get-ChildItem (Join-Path $SdkRoot "ndk") -Directory | Sort-Object Name -Descending | Select-Object -First 1
    if ($ver -and (Test-Path (Join-Path $ver.FullName "build\cmake\android.toolchain.cmake"))) {
        $NdkRoot = $ver.FullName
    }
}
if (-not $NdkRoot -or -not (Test-Path (Join-Path $NdkRoot "build\cmake\android.toolchain.cmake"))) {
    throw "未找到 Android NDK，请设置 ANDROID_NDK_HOME / ANDROID_HOME 或通过 -NdkRoot 参数指定。"
}

if (-not $CmakeExe) {
    $cmd = Get-Command cmake -ErrorAction SilentlyContinue
    if ($cmd) {
        $CmakeExe = $cmd.Source
    } elseif ($SdkRoot -and (Test-Path (Join-Path $SdkRoot "cmake"))) {
        $found = Get-ChildItem (Join-Path $SdkRoot "cmake") -Filter "cmake.exe" -Recurse -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
        if ($found) { $CmakeExe = $found }
    } elseif (Test-Path "C:\Program Files\CMake\bin\cmake.exe") {
        $CmakeExe = "C:\Program Files\CMake\bin\cmake.exe"
    }
}
if (-not $CmakeExe -or -not (Test-Path $CmakeExe)) {
    throw "未找到 cmake.exe，请安装 CMake 并加入 PATH，或通过 -CmakeExe 参数指定。"
}

if (-not $NinjaExe) {
    $cmd = Get-Command ninja -ErrorAction SilentlyContinue
    if ($cmd) {
        $NinjaExe = $cmd.Source
    } elseif ($SdkRoot -and (Test-Path (Join-Path $SdkRoot "cmake"))) {
        $found = Get-ChildItem (Join-Path $SdkRoot "cmake") -Filter "ninja.exe" -Recurse -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
        if ($found) { $NinjaExe = $found }
    }
}
if (-not $NinjaExe -or -not (Test-Path $NinjaExe)) {
    throw "未找到 ninja.exe，请安装 Ninja (或在 Android SDK Manager 中安装 CMake 组件) 并加入 PATH，或通过 -NinjaExe 指定。"
}

Write-Host "[Android] SDK:   $SdkRoot" -ForegroundColor DarkCyan
Write-Host "[Android] NDK:   $NdkRoot" -ForegroundColor DarkCyan
Write-Host "[Android] CMake: $CmakeExe" -ForegroundColor DarkCyan
Write-Host "[Android] Ninja: $NinjaExe" -ForegroundColor DarkCyan

$DexFile = Join-Path $ProjectRoot "dist\dex\autoplay.dex"
$UiHostApk = Join-Path $ProjectRoot "dist\dex\autoplay-uihost.apk"
$AppApkDex = Join-Path $ProjectRoot "dist\app-apk\classes.dex"
$LuaJitPrebuilt = Join-Path $ProjectRoot "third_party\luajit-prebuilt"
$LuaJitHostDir = Join-Path $LuaJitPrebuilt "host"
$CoreNativeDir = Join-Path $ProjectRoot "runtime\core"
$LuaSdkDir = Join-Path $ProjectRoot "runtime\lua-sdk"
$ShellCppDir = Join-Path $ProjectRoot "runtime\shell-cpp"
$TouchNativeDir = Join-Path $ProjectRoot "runtime\native\touch"
$FilesNativeDir = Join-Path $ProjectRoot "runtime\native\files"
$ImagesNativeDir = Join-Path $ProjectRoot "runtime\native\images"
$HttpsNativeDir = Join-Path $ProjectRoot "runtime\native\https"
$SysNativeDir = Join-Path $ProjectRoot "runtime\native\sys"
$PpocrNativeDir = Join-Path $ProjectRoot "runtime\native\ppocr"
$YoloNativeDir = Join-Path $ProjectRoot "runtime\native\yolo"
$NcnnRoot = Join-Path $ProjectRoot "third_party\ncnn-android-shared"
$PpocrAssetsDir = Join-Path $ProjectRoot "assets\ppocr"
$DistDir = Join-Path $ProjectRoot "dist"
$ToolchainFile = Join-Path $NdkRoot "build\cmake\android.toolchain.cmake"

$AbiToTriple = @{
    "arm64-v8a"   = "aarch64-linux-android"
    "armeabi-v7a" = "arm-linux-androideabi"
    "x86_64"      = "x86_64-linux-android"
    "x86"         = "i686-linux-android"
}

# ==================== 2. 编译 Java DEX / UIHost APK / 独立 APK 模板 ====================
if (-not $SkipDex -or -not (Test-Path $DexFile)) {
    Write-Host "=== [Step 1] 编译 Java 系统引擎 DEX ===" -ForegroundColor Cyan
    & (Join-Path $ProjectRoot "tools\build_dex.ps1") -SdkRoot $SdkRoot -MinApi $ApiLevel
    if ($LASTEXITCODE -ne 0) { throw "DEX 编译失败" }
}
if (-not $SkipDex -or -not (Test-Path $UiHostApk)) {
    Write-Host "=== [Step 1.5] 构建 Android 15+ 轻量化悬浮窗宿主 APK ===" -ForegroundColor Cyan
    & (Join-Path $ProjectRoot "tools\build_uihost_apk.ps1") -SdkRoot $SdkRoot -MinApi $ApiLevel
    if ($LASTEXITCODE -ne 0) { throw "UIHost APK 构建失败" }
}
if (-not $SkipDex -or -not (Test-Path $AppApkDex)) {
    Write-Host "=== [Step 1.8] 构建独立 APK 打包外壳模板 ===" -ForegroundColor Cyan
    & (Join-Path $ProjectRoot "tools\build_app_apk_template.ps1") -SdkRoot $SdkRoot -MinApi $ApiLevel
    if ($LASTEXITCODE -ne 0) { throw "AppAPK 模板构建失败" }
}

# ==================== 3. 检查并编译 LuaJIT (宿主机 + 4 ABI) ====================
$needLuaJit = (-not (Test-Path (Join-Path $LuaJitHostDir "luajit-64.exe"))) -or (-not (Test-Path (Join-Path $LuaJitHostDir "luajit-32.exe")))
foreach ($abi in $Abis) {
    $libPath = Join-Path $LuaJitPrebuilt "android\$abi\libluajit.a"
    $soPath  = Join-Path $LuaJitPrebuilt "android\$abi\libluajit.so"
    if (-not (Test-Path $libPath) -or -not (Test-Path $soPath)) {
        $needLuaJit = $true
        break
    }
}
if ($needLuaJit) {
    Write-Host "=== 未检测到完整 LuaJIT 预编译库，自动编译 LuaJIT ===" -ForegroundColor Yellow
    & (Join-Path $ProjectRoot "tools\build_luajit.ps1") -NdkRoot $NdkRoot -MsysRoot $MsysRoot -ApiLevel $ApiLevel
    if ($LASTEXITCODE -ne 0) { throw "LuaJIT 编译失败" }
}

# ==================== 4. 逐 ABI 构建 libautoplay.so、外壳与全部原生子库 ====================
foreach ($abi in $Abis) {
    Write-Host ""
    Write-Host "=== [Step 2] 构建统一后端 libautoplay.so 与全部模块 ABI: $abi ===" -ForegroundColor Cyan

    $OutAbiDir = Join-Path $DistDir $abi
    New-Item -ItemType Directory -Force -Path $OutAbiDir | Out-Null

    # 4.0 导出独立共享库 libluajit.so 与 libc++_shared.so（支持薄包动态链接模式）
    $LuaJitSoSrc = Join-Path $LuaJitPrebuilt "android\$abi\libluajit.so"
    if (Test-Path $LuaJitSoSrc) {
        Copy-Item -Path $LuaJitSoSrc -Destination (Join-Path $OutAbiDir "libluajit.so") -Force
    }
    $triple = $AbiToTriple[$abi]
    if ($triple) {
        $LibcxxSrc = Join-Path $NdkRoot "toolchains\llvm\prebuilt\windows-x86_64\sysroot\usr\lib\$triple\libc++_shared.so"
        if (Test-Path $LibcxxSrc) {
            Copy-Item -Path $LibcxxSrc -Destination (Join-Path $OutAbiDir "libc++_shared.so") -Force
        }
    }

    # 4.1 编译统一后端核心库 libautoplay.so
    $CoreBuildDir = Join-Path $ProjectRoot "build\core\$abi"
    & $CmakeExe -S $CoreNativeDir -B $CoreBuildDir -G Ninja `
        "-DCMAKE_MAKE_PROGRAM=$NinjaExe" `
        "-DCMAKE_TOOLCHAIN_FILE=$ToolchainFile" `
        "-DANDROID_ABI=$abi" `
        "-DANDROID_PLATFORM=android-$ApiLevel" `
        "-DANDROID_STL=c++_static" `
        "-DCMAKE_BUILD_TYPE=Release"
    if ($LASTEXITCODE -ne 0) { throw "CMake 配置 autoplay-core ($abi) 失败" }

    & $CmakeExe --build $CoreBuildDir --parallel 8
    if ($LASTEXITCODE -ne 0) { throw "编译 libautoplay.so ($abi) 失败" }
    Copy-Item -Path (Join-Path $CoreBuildDir "libautoplay.so") -Destination (Join-Path $OutAbiDir "libautoplay.so") -Force

    # 4.2 编译极简 Lua 代理字节码 -> embedded_sdk.h 并构建轻量外壳 autoplay
    $AbiBuildDir = Join-Path $ProjectRoot "build\native\$abi"
    $GenDir = Join-Path $AbiBuildDir "generated"
    New-Item -ItemType Directory -Force -Path $GenDir | Out-Null

    & python (Join-Path $ProjectRoot "tools\pack_assets.py") `
        --abi $abi `
        --luajit-host-dir $LuaJitHostDir `
        --lua-sdk-dir $LuaSdkDir `
        --out-dir $GenDir
    if ($LASTEXITCODE -ne 0) { throw "打包 $abi 极简 Lua 代理字节码失败" }

    & $CmakeExe -S $ShellCppDir -B $AbiBuildDir -G Ninja `
        "-DCMAKE_MAKE_PROGRAM=$NinjaExe" `
        "-DCMAKE_TOOLCHAIN_FILE=$ToolchainFile" `
        "-DANDROID_ABI=$abi" `
        "-DANDROID_PLATFORM=android-$ApiLevel" `
        "-DANDROID_STL=c++_static" `
        "-DCMAKE_BUILD_TYPE=Release" `
        "-DLUAJIT_PREBUILT_DIR=$LuaJitPrebuilt" `
        "-DGENERATED_ASSETS_DIR=$GenDir"
    if ($LASTEXITCODE -ne 0) { throw "CMake 配置 shell-cpp ($abi) 失败" }

    & $CmakeExe --build $AbiBuildDir --parallel 8
    if ($LASTEXITCODE -ne 0) { throw "编译 autoplay 外壳 ($abi) 失败" }
    Copy-Item -Path (Join-Path $AbiBuildDir "autoplay") -Destination (Join-Path $OutAbiDir "autoplay") -Force

    # 4.3 编译 5 个无 NCNN 依赖原生共享库 (touch / files / images / https / sys)
    $simpleModules = @(
        @{ Name = "touch";  Src = $TouchNativeDir;  Out = "libautoplay_touch.so" },
        @{ Name = "files";  Src = $FilesNativeDir;  Out = "libautoplay_files.so" },
        @{ Name = "images"; Src = $ImagesNativeDir; Out = "libautoplay_images.so" },
        @{ Name = "https";  Src = $HttpsNativeDir;  Out = "libautoplay_https.so" },
        @{ Name = "sys";    Src = $SysNativeDir;    Out = "libautoplay_sys.so" }
    )
    foreach ($mod in $simpleModules) {
        $bdir = Join-Path $ProjectRoot "build\$($mod.Name)\$abi"
        & $CmakeExe -S $mod.Src -B $bdir -G Ninja `
            "-DCMAKE_MAKE_PROGRAM=$NinjaExe" `
            "-DCMAKE_TOOLCHAIN_FILE=$ToolchainFile" `
            "-DANDROID_ABI=$abi" `
            "-DANDROID_PLATFORM=android-$ApiLevel" `
            "-DANDROID_STL=c++_static" `
            "-DCMAKE_BUILD_TYPE=Release"
        if ($LASTEXITCODE -ne 0) { throw "CMake 配置 $($mod.Name) ($abi) 失败" }

        & $CmakeExe --build $bdir --parallel 8
        if ($LASTEXITCODE -ne 0) { throw "编译 $($mod.Out) ($abi) 失败" }
        Copy-Item -Path (Join-Path $bdir $mod.Out) -Destination (Join-Path $OutAbiDir $mod.Out) -Force
    }

    # 4.4 复制共享推理底座 libncnn.so 并编译 ppocr / yolo
    $NcnnSoSrc = Join-Path $NcnnRoot "$abi\lib\libncnn.so"
    if (-not (Test-Path $NcnnSoSrc)) {
        throw "未找到共享 NCNN 底座: $NcnnSoSrc（请先运行根目录 scripts\fetch_deps.ps1）"
    }
    Copy-Item -Path $NcnnSoSrc -Destination (Join-Path $OutAbiDir "libncnn.so") -Force

    $aiModules = @(
        @{ Name = "ppocr"; Src = $PpocrNativeDir; Out = "libautoplay_ppocr.so" },
        @{ Name = "yolo";  Src = $YoloNativeDir;  Out = "libautoplay_yolo.so" }
    )
    foreach ($mod in $aiModules) {
        $bdir = Join-Path $ProjectRoot "build\$($mod.Name)\$abi"
        & $CmakeExe -S $mod.Src -B $bdir -G Ninja `
            "-DCMAKE_MAKE_PROGRAM=$NinjaExe" `
            "-DCMAKE_TOOLCHAIN_FILE=$ToolchainFile" `
            "-DANDROID_ABI=$abi" `
            "-DANDROID_PLATFORM=android-$ApiLevel" `
            "-DANDROID_STL=c++_static" `
            "-DCMAKE_BUILD_TYPE=Release" `
            "-DNCNN_ROOT=$NcnnRoot"
        if ($LASTEXITCODE -ne 0) { throw "CMake 配置 $($mod.Name) ($abi) 失败" }

        & $CmakeExe --build $bdir --parallel 8
        if ($LASTEXITCODE -ne 0) { throw "编译 $($mod.Out) ($abi) 失败" }
        Copy-Item -Path (Join-Path $bdir $mod.Out) -Destination (Join-Path $OutAbiDir $mod.Out) -Force
    }
}

# ==================== 5. 同步 PP-OCR 模型、C 头文件与 Lua SDK ====================
if (Test-Path $PpocrAssetsDir) {
    $DistModelsDir = Join-Path $DistDir "models\ppocr"
    foreach ($ver in @("v5", "v6")) {
        $srcVer = Join-Path $PpocrAssetsDir $ver
        if (Test-Path $srcVer) {
            $dstVer = Join-Path $DistModelsDir $ver
            New-Item -ItemType Directory -Force -Path $dstVer | Out-Null
            Copy-Item -Path (Join-Path $srcVer "*") -Destination $dstVer -Force
        }
    }
}

$DistIncDir = Join-Path $DistDir "include"
New-Item -ItemType Directory -Force -Path $DistIncDir | Out-Null
Copy-Item -Path (Join-Path $CoreNativeDir "include\autoplay.h") -Destination (Join-Path $DistIncDir "autoplay.h") -Force

$DistLuaSdkDir = Join-Path $DistDir "lua-sdk"
New-Item -ItemType Directory -Force -Path $DistLuaSdkDir | Out-Null
Copy-Item -Path (Join-Path $LuaSdkDir "*.lua") -Destination $DistLuaSdkDir -Force

Write-Host ""
Write-Host "=== Android 引擎全部构建完成！产物位于 Android\dist\ ===" -ForegroundColor Green
Write-Host ("  {0,-12} -> {1} ({2:N0} bytes)" -f "dex", $DexFile, (Get-Item $DexFile).Length)
foreach ($abi in $Abis) {
    $bin      = Get-Item (Join-Path $DistDir "$abi\autoplay")
    $coreSo   = Get-Item (Join-Path $DistDir "$abi\libautoplay.so")
    $luajitSo = Get-Item (Join-Path $DistDir "$abi\libluajit.so")
    $imagesSo = Get-Item (Join-Path $DistDir "$abi\libautoplay_images.so")
    $ncnnSo   = Get-Item (Join-Path $DistDir "$abi\libncnn.so")
    Write-Host ("  {0,-12} -> autoplay ({1:N0} B) | core.so ({2:N0} B) | luajit.so ({3:N0} B) | images ({4:N0} B) | ncnn ({5:N0} B)" -f $abi, $bin.Length, $coreSo.Length, $luajitSo.Length, $imagesSo.Length, $ncnnSo.Length)
}
