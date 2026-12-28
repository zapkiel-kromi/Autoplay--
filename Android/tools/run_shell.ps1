param(
    [string]$Abi = "",
    [string]$Script = "",
    [string]$AdbPath = "",
    [string[]]$ExtraArgs = @()
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

if (-not $AdbPath) {
    $cmd = Get-Command adb -ErrorAction SilentlyContinue
    if ($cmd) {
        $AdbPath = $cmd.Source
    } else {
        $adbCands = @(
            (Join-Path (Split-Path -Parent $ProjectRoot) "dist\AutoPlay-IDE\tools\scrcpy\adb.exe"),
            (Join-Path (Split-Path -Parent $ProjectRoot) "AutoPlayIde\third_party\scrcpy\adb.exe"),
            (Join-Path "$env:ANDROID_HOME" "platform-tools\adb.exe"),
            (Join-Path "$env:ANDROID_SDK_ROOT" "platform-tools\adb.exe"),
            (Join-Path "$env:LOCALAPPDATA" "Android\Sdk\platform-tools\adb.exe")
        )
        foreach ($cand in $adbCands) {
            if ($cand -and (Test-Path $cand)) {
                $AdbPath = $cand
                break
            }
        }
    }
    if (-not $AdbPath) {
        throw "未找到 adb.exe，请通过 -AdbPath 指定、设置 ANDROID_HOME 或将 adb 加入 PATH。"
    }
}

& $AdbPath start-server | Out-Null
& $AdbPath wait-for-device

if (-not $Abi) {
    $Abi = (& $AdbPath shell "getprop ro.product.cpu.abi").Trim()
    Write-Host "[Run] 自动检测到设备主 ABI: $Abi"
}

$BinFile = Join-Path $ProjectRoot "dist\$Abi\autoplay"
if (-not (Test-Path $BinFile)) {
    Write-Host "[Run] 未找到 $BinFile，自动构建对应 ABI..."
    & (Join-Path $ProjectRoot "tools\build_all.ps1") -Abis @($Abi)
}

$DebugDir = "/data/local/tmp/autoplay/debug"
$DebugBin = "$DebugDir/autoplay"
$RuntimeDir = "/data/local/tmp/autoplay"

& $AdbPath shell "[ -f '$RuntimeDir' ] && rm -f '$RuntimeDir'; [ -d '$DebugBin' ] && rm -rf '$DebugBin'; mkdir -p '$DebugDir'"

Write-Host "[Run] 同步运行环境 ($Abi): autoplay + dex + uihost.apk + .so ..."
& $AdbPath push $BinFile $DebugBin | Out-Null
if ($LASTEXITCODE -ne 0) { throw "adb push autoplay 失败" }

foreach ($dexFile in @("autoplay.dex", "autoplay-uihost.apk")) {
    $p = Join-Path $ProjectRoot "dist\dex\$dexFile"
    if (Test-Path $p) {
        & $AdbPath push $p "$RuntimeDir/$dexFile" | Out-Null
    }
}

foreach ($soName in @(
    "libautoplay.so",
    "libluajit.so",
    "libautoplay_touch.so",
    "libautoplay_files.so",
    "libautoplay_images.so",
    "libautoplay_https.so",
    "libautoplay_sys.so",
    "libautoplay_ppocr.so",
    "libautoplay_yolo.so"
)) {
    $soPath = Join-Path $ProjectRoot "dist\$Abi\$soName"
    if (Test-Path $soPath) {
        & $AdbPath push $soPath "$RuntimeDir/$soName" | Out-Null
    }
}
& $AdbPath shell "chmod 755 '$DebugBin' '$RuntimeDir/libautoplay.so' 2>/dev/null; chmod 644 '$RuntimeDir'/libautoplay_*.so '$RuntimeDir/libluajit.so' 2>/dev/null"

if (-not $Script) {
    $Script = Join-Path $ProjectRoot "scripts\main.lua"
}
if (Test-Path $Script) {
    & $AdbPath push $Script "$DebugDir/main.lua" | Out-Null
    $argStr = "--script '$DebugDir/main.lua' " + ($ExtraArgs -join " ")
} else {
    $argStr = ($ExtraArgs -join " ")
}

Write-Host "[Run] 执行 $DebugBin $argStr"
& $AdbPath shell "AUTOPLAY_RUNTIME_DIR='$RuntimeDir' LD_LIBRARY_PATH='${RuntimeDir}:/data/local/tmp' '$DebugBin' $argStr"
