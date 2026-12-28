param(
    [string]$SdkRoot = "",
    [int]$MinApi = 24
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

# 1. 自动解析 Android SDK 路径
$candidateSdks = @(
    $SdkRoot,
    $env:ANDROID_HOME,
    $env:ANDROID_SDK_ROOT,
    "$env:LOCALAPPDATA\Android\Sdk"
) | Where-Object { $_ -and (Test-Path $_) }

$ResolvedSdk = $null
foreach ($sdk in $candidateSdks) {
    if ((Test-Path (Join-Path $sdk "platforms")) -and (Test-Path (Join-Path $sdk "build-tools"))) {
        $ResolvedSdk = $sdk
        break
    }
}
if (-not $ResolvedSdk) {
    throw "未找到 Android SDK"
}

$AndroidJar = Get-ChildItem -Path (Join-Path $ResolvedSdk "platforms") -Filter "android.jar" -Recurse |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
$BuildToolsDir = Get-ChildItem -Path (Join-Path $ResolvedSdk "build-tools") -Directory |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName

$Aapt2Exe = Join-Path $BuildToolsDir "aapt2.exe"
$D8Bat = Join-Path $BuildToolsDir "d8.bat"
$ZipAlignExe = Join-Path $BuildToolsDir "zipalign.exe"
$ApkSignerBat = Join-Path $BuildToolsDir "apksigner.bat"

foreach ($tool in @($AndroidJar, $Aapt2Exe, $D8Bat, $ZipAlignExe, $ApkSignerBat)) {
    if (-not (Test-Path $tool)) { throw "缺少构建工具: $tool" }
}

$WorkDir = Join-Path $ProjectRoot "build\uihost"
$StubClassesDir = Join-Path $WorkDir "stub_classes"
$ClassesDir = Join-Path $WorkDir "classes"
$DexOutDir = Join-Path $WorkDir "dex"
$KeystorePath = Join-Path $WorkDir "uihost.keystore"
$DistApk = Join-Path $ProjectRoot "dist\dex\autoplay-uihost.apk"

New-Item -ItemType Directory -Force -Path $WorkDir, (Split-Path $DistApk) | Out-Null
foreach ($d in @($StubClassesDir, $ClassesDir, $DexOutDir)) {
    if (Test-Path $d) { Remove-Item -Recurse -Force $d }
    New-Item -ItemType Directory -Force -Path $d | Out-Null
}

# 2. 编译 compile-only stub
$StubDir = Join-Path $ProjectRoot "runtime\engine-java\stubs"
$JavacCp = $AndroidJar
if (Test-Path $StubDir) {
    $StubFiles = @(Get-ChildItem -Path $StubDir -Filter "*.java" -Recurse | ForEach-Object { $_.FullName })
    if ($StubFiles.Count -gt 0) {
        & javac -encoding UTF-8 -source 8 -target 8 "-Xlint:-options" -classpath $AndroidJar -d $StubClassesDir $StubFiles
        if ($LASTEXITCODE -ne 0) { throw "UiHost stub 编译失败" }
        $JavacCp = "$AndroidJar;$StubClassesDir"
    }
}

# 3. 编译 NativeUiEngine.java + FlatUiManager.java + VDisplayPreviewManager.java + HudManager.java + UiHostService.java
$NativeUiJava = Join-Path $ProjectRoot "runtime\engine-java\src\main\java\com\autoplay\engine\ui\NativeUiEngine.java"
$FlatUiJava = Join-Path $ProjectRoot "runtime\engine-java\src\main\java\com\autoplay\engine\ui\FlatUiManager.java"
$PreviewMgrJava = Join-Path $ProjectRoot "runtime\engine-java\src\main\java\com\autoplay\engine\ui\VDisplayPreviewManager.java"
$HudMgrJava = Join-Path $ProjectRoot "runtime\engine-java\src\main\java\com\autoplay\engine\ui\HudManager.java"
$UiHostJavaFiles = @(Get-ChildItem -Path (Join-Path $ProjectRoot "runtime\uihost-apk\src\main\java") -Filter "*.java" -Recurse | ForEach-Object { $_.FullName })
$AllJavaFiles = @($NativeUiJava, $FlatUiJava, $PreviewMgrJava, $HudMgrJava) + $UiHostJavaFiles

Write-Host "[UIHost] 正在编译 $($AllJavaFiles.Count) 个 Java 文件..." -ForegroundColor Cyan
& javac -encoding UTF-8 -source 8 -target 8 "-Xlint:-options" -classpath $JavacCp -d $ClassesDir $AllJavaFiles
if ($LASTEXITCODE -ne 0) { throw "UiHost javac 编译失败" }

# 4. 归档为 classes.jar 再打包 classes.dex（规避 Windows 命令行长度上限）
$TempClassesJar = Join-Path $WorkDir "classes.jar"
& jar cf $TempClassesJar -C $ClassesDir .
if ($LASTEXITCODE -ne 0) { throw "UiHost jar 归档失败" }
& $D8Bat --release --min-api $MinApi --lib $AndroidJar --output $DexOutDir $TempClassesJar
if ($LASTEXITCODE -ne 0) { throw "UiHost d8 打包失败" }

# 5. 使用 aapt2 链接 AndroidManifest.xml 生成最小 APK 框架
$ManifestPath = Join-Path $ProjectRoot "runtime\uihost-apk\AndroidManifest.xml"
$BaseApk = Join-Path $WorkDir "base.apk"
$AlignedApk = Join-Path $WorkDir "aligned.apk"
if (Test-Path $BaseApk) { Remove-Item -Force $BaseApk }
if (Test-Path $AlignedApk) { Remove-Item -Force $AlignedApk }

& $Aapt2Exe link -I $AndroidJar --manifest $ManifestPath -o $BaseApk --min-sdk-version $MinApi --target-sdk-version 34
if ($LASTEXITCODE -ne 0) { throw "aapt2 link 失败" }

# 6. 将 classes.dex 写入 APK 并执行 zipalign
$ClassesDex = Join-Path $DexOutDir "classes.dex"
& python -c "import zipfile, sys; z = zipfile.ZipFile(sys.argv[1], 'a'); z.write(sys.argv[2], 'classes.dex', compress_type=zipfile.ZIP_DEFLATED); z.close()" $BaseApk $ClassesDex
if ($LASTEXITCODE -ne 0) { throw "注入 classes.dex 到 APK 失败" }

& $ZipAlignExe -f -p 4 $BaseApk $AlignedApk
if ($LASTEXITCODE -ne 0) { throw "zipalign 失败" }

# 7. 自动生成持久化签名密钥并执行 APK V1+V2+V3 签名
if (-not (Test-Path $KeystorePath)) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & keytool -genkeypair -keystore $KeystorePath -storepass autoplay123 -alias autoplay -keypass autoplay123 -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=AutoPlay,O=AutoPlay,C=CN" 2>&1 | Out-Null
    $ktExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($ktExit -ne 0) { throw "keytool 生成签名密钥失败 (exit=$ktExit)" }
}

& $ApkSignerBat sign --ks $KeystorePath --ks-pass pass:autoplay123 --ks-key-alias autoplay --key-pass pass:autoplay123 --out $DistApk $AlignedApk
if ($LASTEXITCODE -ne 0) { throw "apksigner 签名失败" }

$apkSize = (Get-Item $DistApk).Length
Write-Host "[UIHost] 轻量化宿主 APK 构建成功: $DistApk ($apkSize bytes)" -ForegroundColor Green
