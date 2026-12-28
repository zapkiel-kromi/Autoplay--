param(
    [string]$NdkRoot = "",
    [string]$MsysRoot = "",
    [int]$ApiLevel = 24,
    [switch]$Force
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)
$LuaJitSrc = Join-Path $ProjectRoot "third_party\luajit\src"
$OutRoot = Join-Path $ProjectRoot "third_party\luajit-prebuilt"

# 1. 自动探测 Android NDK
if (-not $NdkRoot) {
    foreach ($cand in @($env:ANDROID_NDK_HOME, $env:ANDROID_NDK_ROOT, $env:NDK_HOME)) {
        if ($cand -and (Test-Path (Join-Path $cand "toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe"))) {
            $NdkRoot = $cand
            break
        }
    }
}
if (-not $NdkRoot) {
    foreach ($sdk in @($env:ANDROID_HOME, $env:ANDROID_SDK_ROOT, "$env:LOCALAPPDATA\Android\Sdk")) {
        if ($sdk -and (Test-Path (Join-Path $sdk "ndk"))) {
            $ver = Get-ChildItem (Join-Path $sdk "ndk") -Directory | Sort-Object Name -Descending | Select-Object -First 1
            if ($ver -and (Test-Path (Join-Path $ver.FullName "toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe"))) {
                $NdkRoot = $ver.FullName
                break
            }
        }
    }
}
if (-not $NdkRoot -or -not (Test-Path (Join-Path $NdkRoot "toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe"))) {
    throw "未找到 Android NDK，请设置 ANDROID_NDK_HOME 环境变量或通过 -NdkRoot 参数指定。"
}

# 2. 自动探测 MSYS2
if (-not $MsysRoot) {
    foreach ($cand in @($env:MSYS2_ROOT, "C:\msys64", "D:\msys64")) {
        if ($cand -and (Test-Path (Join-Path $cand "usr\bin\bash.exe"))) {
            $MsysRoot = $cand
            break
        }
    }
}
$BashExe = if ($MsysRoot) { Join-Path $MsysRoot "usr\bin\bash.exe" } else { "" }

if (-not (Test-Path (Join-Path $LuaJitSrc "Makefile"))) {
    throw "未找到 LuaJIT 源码: $LuaJitSrc（请先运行根目录 scripts\fetch_deps.ps1 拉取依赖）"
}
if (-not $BashExe -or -not (Test-Path $BashExe)) {
    throw "未找到 MSYS2 bash.exe（默认查找 C:\msys64），请安装 MSYS2 (含 mingw-w64-x86_64-gcc 与 mingw-w64-i686-gcc) 并通过 -MsysRoot 或 MSYS2_ROOT 指定。"
}

function To-MsysPath([string]$winPath) {
    $p = $winPath -replace '\\', '/'
    if ($p -match '^([A-Za-z]):/(.*)$') {
        return "/" + $Matches[1].ToLower() + "/" + $Matches[2]
    }
    return $p
}

function To-SlashPath([string]$winPath) {
    return ($winPath -replace '\\', '/')
}

$MsysSrc = To-MsysPath $LuaJitSrc
$MsysOut = To-MsysPath $OutRoot
$MsysNdkPrebuiltBin = To-MsysPath (Join-Path $NdkRoot "prebuilt\windows-x86_64\bin")

$gitCmd = Get-Command git -ErrorAction SilentlyContinue
$MsysGitBin = if ($gitCmd) { To-MsysPath (Split-Path -Parent $gitCmd.Source) } else { "" }
$ExtraPathPrefix = if ($MsysGitBin) { "${MsysNdkPrebuiltBin}:${MsysGitBin}" } else { "${MsysNdkPrebuiltBin}" }

# 传给 Windows 原生 make.exe / clang.exe 的路径统一用正斜杠，防止 MSYS 转换为反斜杠被 /usr/bin/sh 吞掉
$WinNdkBin = To-SlashPath (Join-Path $NdkRoot "toolchains\llvm\prebuilt\windows-x86_64\bin")
$WinSysroot = To-SlashPath (Join-Path $NdkRoot "toolchains\llvm\prebuilt\windows-x86_64\sysroot")
$WinMsysRoot = To-SlashPath $MsysRoot
$ForceFlag = if ($Force) { "1" } else { "0" }

$bashScript = @"
set -euo pipefail
export MSYS2_ARG_CONV_EXCL="*"
export PATH="${ExtraPathPrefix}:/usr/bin:`$PATH"

SRC="$MsysSrc"
OUT="$MsysOut"
MAKE="${MsysNdkPrebuiltBin}/make.exe"
CLANG="$WinNdkBin/clang.exe"
AR="$WinNdkBin/llvm-ar.exe rcus"
STRIP="$WinNdkBin/llvm-strip.exe"
SYSROOT="$WinSysroot"
GCC64="$WinMsysRoot/mingw64/bin/gcc.exe"
GCC32="$WinMsysRoot/mingw32/bin/gcc.exe"
RELVER_CMD='git show -s --format=%ct >luajit_relver.txt 2>/dev/null || cat ../.relver >luajit_relver.txt'
FORCE="$ForceFlag"

mkdir -p "`$OUT/host" "`$OUT/include"

if [ "`$FORCE" = "1" ] || [ ! -f "`$OUT/host/luajit-64.exe" ]; then
    echo "=== [1/6] 编译宿主机 luajit-64.exe (LJ_GC64=1) ==="
    cd "`$SRC"
    "`$MAKE" clean
    PATH="/mingw64/bin:${ExtraPathPrefix}:/usr/bin:`$PATH" "`$MAKE" -j8 \
        HOST_SYS=Windows TARGET_SYS=Windows \
        GIT_RELVER="`$RELVER_CMD" \
        CC="`$GCC64" \
        BUILDMODE=static \
        TARGET_LDFLAGS="-static" \
        amalg
    cp "`$SRC/luajit.exe" "`$OUT/host/luajit-64.exe"
    rm -rf "`$OUT/host/jit"
    cp -r "`$SRC/jit" "`$OUT/host/jit"
    cp "`$SRC/lua.h" "`$SRC/lauxlib.h" "`$SRC/lualib.h" "`$SRC/luaconf.h" "`$SRC/luajit.h" "`$SRC/lua.hpp" "`$OUT/include/"
else
    echo "=== [1/6] 已存在 luajit-64.exe，跳过 ==="
fi

if [ "`$FORCE" = "1" ] || [ ! -f "`$OUT/host/luajit-32.exe" ]; then
    echo "=== [2/6] 编译宿主机 luajit-32.exe (LJ_GC64=0) ==="
    cd "`$SRC"
    "`$MAKE" clean
    PATH="/mingw32/bin:${ExtraPathPrefix}:/usr/bin:`$PATH" "`$MAKE" -j8 \
        HOST_SYS=Windows TARGET_SYS=Windows \
        GIT_RELVER="`$RELVER_CMD" \
        CC="`$GCC32" \
        BUILDMODE=static \
        TARGET_LDFLAGS="-static" \
        amalg
    cp "`$SRC/luajit.exe" "`$OUT/host/luajit-32.exe"
else
    echo "=== [2/6] 已存在 luajit-32.exe，跳过 ==="
fi

build_android_abi() {
    local ABI="`$1"
    local TRIPLE="`$2"
    local HOST_MINGW="`$3"
    local HOST_GCC="`$4"

    if [ "`$FORCE" != "1" ] && [ -f "`$OUT/android/`$ABI/libluajit.a" ] && [ -f "`$OUT/android/`$ABI/libluajit.so" ]; then
        echo "=== 已存在 Android ABI: `$ABI (libluajit.a + libluajit.so)，跳过 ==="
        return
    fi

    echo "=== 编译 Android ABI: `$ABI (`$TRIPLE) ==="
    cd "`$SRC"
    "`$MAKE" clean
    PATH="`$HOST_MINGW/bin:${ExtraPathPrefix}:/usr/bin:`$PATH" "`$MAKE" -j8 \
        HOST_SYS=Windows \
        GIT_RELVER="`$RELVER_CMD" \
        HOST_CC="`$HOST_GCC" \
        HOST_LDFLAGS="-static" \
        TARGET_SYS=Linux \
        BUILDMODE=static \
        STATIC_CC="`$CLANG --target=`$TRIPLE --sysroot=`$SYSROOT -fPIC" \
        DYNAMIC_CC="`$CLANG --target=`$TRIPLE --sysroot=`$SYSROOT -fPIC" \
        TARGET_LD="`$CLANG --target=`$TRIPLE --sysroot=`$SYSROOT" \
        TARGET_AR="`$AR" \
        TARGET_STRIP="`$STRIP" \
        libluajit.a

    mkdir -p "`$OUT/android/`$ABI"
    cp "`$SRC/libluajit.a" "`$OUT/android/`$ABI/libluajit.a"
    "`$CLANG" --target="`$TRIPLE" --sysroot="`$SYSROOT" \
        -shared -Wl,-soname,libluajit.so -Wl,--no-undefined \
        -Wl,--whole-archive "`$OUT/android/`$ABI/libluajit.a" -Wl,--no-whole-archive \
        -lm -ldl -Wl,-s \
        -o "`$OUT/android/`$ABI/libluajit.so"
    ls -lh "`$OUT/android/`$ABI/libluajit.a" "`$OUT/android/`$ABI/libluajit.so"
}

build_android_abi "arm64-v8a"   "aarch64-linux-android$ApiLevel"     "/mingw64" "`$GCC64"
build_android_abi "armeabi-v7a" "armv7a-linux-androideabi$ApiLevel"  "/mingw32" "`$GCC32"
build_android_abi "x86_64"      "x86_64-linux-android$ApiLevel"      "/mingw64" "`$GCC64"
build_android_abi "x86"         "i686-linux-android$ApiLevel"        "/mingw32" "`$GCC32"

"`$MAKE" clean
echo "=== 全部 LuaJIT 宿主机与 4 大 Android ABI 库编译完成！ ==="
"@

$TmpSh = Join-Path $ProjectRoot "build\build_luajit_tmp.sh"
New-Item -ItemType Directory -Force -Path (Split-Path $TmpSh) | Out-Null
[System.IO.File]::WriteAllText($TmpSh, ($bashScript -replace "`r`n", "`n"), (New-Object System.Text.UTF8Encoding($false)))

$MsysTmpSh = To-MsysPath $TmpSh
& $BashExe $MsysTmpSh
if ($LASTEXITCODE -ne 0) {
    throw "LuaJIT 编译失败 (exit code: $LASTEXITCODE)"
}
Remove-Item -ErrorAction SilentlyContinue $TmpSh
