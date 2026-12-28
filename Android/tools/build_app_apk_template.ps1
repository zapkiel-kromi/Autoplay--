param(
    [string]$SdkRoot = "",
    [int]$MinApi = 24
)

$ErrorActionPreference = "Stop"
$ProjectRoot = Split-Path -Parent (Split-Path -Parent $MyInvocation.MyCommand.Path)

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
if (-not $ResolvedSdk) { throw "未找到 Android SDK" }

$AndroidJar = Get-ChildItem -Path (Join-Path $ResolvedSdk "platforms") -Filter "android.jar" -Recurse |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
$BuildToolsDir = Get-ChildItem -Path (Join-Path $ResolvedSdk "build-tools") -Directory |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName

$D8Bat = Join-Path $BuildToolsDir "d8.bat"
if (-not (Test-Path $D8Bat)) { throw "缺少 d8.bat: $D8Bat" }

$WorkDir = Join-Path $ProjectRoot "build\app-apk"
$ClassesDir = Join-Path $WorkDir "classes"
$DexOutDir = Join-Path $WorkDir "dex"
$DistOutDir = Join-Path $ProjectRoot "dist\app-apk"

New-Item -ItemType Directory -Force -Path $WorkDir, $DistOutDir | Out-Null
foreach ($d in @($ClassesDir, $DexOutDir)) {
    if (Test-Path $d) { Remove-Item -Recurse -Force $d }
    New-Item -ItemType Directory -Force -Path $d | Out-Null
}

$JavaFiles = @(Get-ChildItem -Path (Join-Path $ProjectRoot "runtime\app-apk\src\main\java") -Filter "*.java" -Recurse | ForEach-Object { $_.FullName })
Write-Host "[AppAPK] 正在编译 $($JavaFiles.Count) 个 Java 文件..." -ForegroundColor Cyan
& javac -encoding UTF-8 -source 8 -target 8 "-Xlint:-options" -classpath $AndroidJar -d $ClassesDir $JavaFiles
if ($LASTEXITCODE -ne 0) { throw "AppAPK javac 编译失败" }

$TempJar = Join-Path $WorkDir "classes.jar"
& jar cf $TempJar -C $ClassesDir .
if ($LASTEXITCODE -ne 0) { throw "AppAPK jar 归档失败" }

& $D8Bat --release --min-api $MinApi --lib $AndroidJar --output $DexOutDir $TempJar
if ($LASTEXITCODE -ne 0) { throw "AppAPK d8 打包失败" }

Copy-Item (Join-Path $DexOutDir "classes.dex") (Join-Path $DistOutDir "classes.dex") -Force

# 提取精简 android-res.jar (仅保留 resources.arsc + AndroidManifest.xml，供离线 aapt2 link 使用，体积约 4.5MB)
$AndroidResJar = Join-Path $DistOutDir "android-res.jar"
& python -c "import zipfile, sys; zi=zipfile.ZipFile(sys.argv[1]); zo=zipfile.ZipFile(sys.argv[2],'w',zipfile.ZIP_DEFLATED); [zo.writestr(i, zi.read(i.filename)) for i in zi.infolist() if i.filename in ('resources.arsc','AndroidManifest.xml')]; zo.close()" $AndroidJar $AndroidResJar
if ($LASTEXITCODE -ne 0) { throw "提取 android-res.jar 失败" }

# 生成持久化发行签名密钥（若不存在）
$KeystorePath = Join-Path $DistOutDir "autoplay-release.keystore"
if (-not (Test-Path $KeystorePath)) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    & keytool -genkeypair -keystore $KeystorePath -storepass autoplay123 -alias autoplay -keypass autoplay123 -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=AutoPlay,O=AutoPlay,C=CN" 2>&1 | Out-Null
    $ktExit = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($ktExit -ne 0) { throw "keytool 生成签名密钥失败 (exit=$ktExit)" }
}

$dexSz = (Get-Item (Join-Path $DistOutDir "classes.dex")).Length
$resSz = (Get-Item $AndroidResJar).Length
Write-Host "[AppAPK] 模板构建成功: classes.dex ($dexSz B) | android-res.jar ($resSz B)" -ForegroundColor Green
