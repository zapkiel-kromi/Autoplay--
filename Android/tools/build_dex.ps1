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
    throw "未找到包含 platforms 和 build-tools 的 Android SDK，请通过 -SdkRoot 参数或 ANDROID_HOME 指定。"
}

# 2. 选择最新的 android.jar 与 d8.bat
$AndroidJar = Get-ChildItem -Path (Join-Path $ResolvedSdk "platforms") -Filter "android.jar" -Recurse |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName
$D8Bat = Get-ChildItem -Path (Join-Path $ResolvedSdk "build-tools") -Filter "d8.bat" -Recurse |
    Sort-Object FullName -Descending | Select-Object -First 1 -ExpandProperty FullName

if (-not $AndroidJar) { throw "未在 $ResolvedSdk\platforms 下找到 android.jar" }
if (-not $D8Bat) { throw "未在 $ResolvedSdk\build-tools 下找到 d8.bat" }

Write-Host "[DEX] SDK:         $ResolvedSdk"
Write-Host "[DEX] android.jar: $AndroidJar"
Write-Host "[DEX] d8:          $D8Bat"

# 3. 隔离的 Java 中间构建目录（不破坏 build/native 缓存）
$JavaBuildDir = Join-Path $ProjectRoot "build\java"
$ClassesDir = Join-Path $JavaBuildDir "classes"
$DexTmpDir = Join-Path $JavaBuildDir "dex_tmp"
$DistDexDir = Join-Path $ProjectRoot "dist\dex"

if (Test-Path $JavaBuildDir) {
    Remove-Item -Recurse -Force $JavaBuildDir
}
New-Item -ItemType Directory -Path $ClassesDir -Force | Out-Null
New-Item -ItemType Directory -Path $DexTmpDir -Force | Out-Null
New-Item -ItemType Directory -Path $DistDexDir -Force | Out-Null

# 4. 编译 Java 源码（含 compile-only framework stubs，仅参与 javac 编译，不打入 DEX）
$StubDir = Join-Path $ProjectRoot "runtime\engine-java\stubs"
$StubClassesDir = Join-Path $JavaBuildDir "stub_classes"
$JavacClasspath = $AndroidJar
if (Test-Path $StubDir) {
    $StubFiles = @(Get-ChildItem -Path $StubDir -Filter "*.java" -Recurse | ForEach-Object { $_.FullName })
    if ($StubFiles.Count -gt 0) {
        New-Item -ItemType Directory -Path $StubClassesDir -Force | Out-Null
        & javac -encoding UTF-8 -source 8 -target 8 "-Xlint:-options" -classpath $AndroidJar -d $StubClassesDir $StubFiles
        if ($LASTEXITCODE -ne 0) {
            throw "javac stub 编译失败 (exit code: $LASTEXITCODE)"
        }
        $JavacClasspath = "$AndroidJar;$StubClassesDir"
    }
}

$SrcDir = Join-Path $ProjectRoot "runtime\engine-java\src\main\java"
$JavaFiles = Get-ChildItem -Path $SrcDir -Filter "*.java" -Recurse | ForEach-Object { $_.FullName }
if ($JavaFiles.Count -eq 0) {
    throw "在 $SrcDir 下未找到任何 .java 文件"
}

Write-Host "[DEX] 正在编译 $($JavaFiles.Count) 个 Java 文件 (Java 8 字节码)..."
& javac -encoding UTF-8 -source 8 -target 8 -Xlint:-options -classpath $JavacClasspath -d $ClassesDir @JavaFiles
if ($LASTEXITCODE -ne 0) {
    throw "javac 编译失败 (exit code: $LASTEXITCODE)"
}

# 5. 先归档为临时 classes.jar（避免 .class 文件过多触发 Windows cmd 8191 字符上限），再用 d8 生成 DEX 与 DEX-JAR
$ClassFiles = @(Get-ChildItem -Path $ClassesDir -Filter "*.class" -Recurse | ForEach-Object { $_.FullName })
$TempClassesJar = Join-Path $JavaBuildDir "classes.jar"
& jar cf $TempClassesJar -C $ClassesDir .
if ($LASTEXITCODE -ne 0) {
    throw "jar 归档 .class 失败 (exit code: $LASTEXITCODE)"
}
Write-Host "[DEX] 正在使用 d8 打包 $($ClassFiles.Count) 个 .class 文件 (min-api=$MinApi)..."

& $D8Bat --release --min-api $MinApi --lib $AndroidJar --output $DexTmpDir $TempClassesJar
if ($LASTEXITCODE -ne 0) {
    throw "d8 编译 DEX 失败 (exit code: $LASTEXITCODE)"
}

$TargetDex = Join-Path $DistDexDir "autoplay.dex"
$TargetJar = Join-Path $DistDexDir "autoplay-dex.jar"
Copy-Item -Path (Join-Path $DexTmpDir "classes.dex") -Destination $TargetDex -Force

& $D8Bat --release --min-api $MinApi --lib $AndroidJar --output $TargetJar $TempClassesJar
if ($LASTEXITCODE -ne 0) {
    throw "d8 编译 DEX JAR 失败 (exit code: $LASTEXITCODE)"
}

Remove-Item -Recurse -Force $DexTmpDir

$dexSize = (Get-Item $TargetDex).Length
$jarSize = (Get-Item $TargetJar).Length
Write-Host "[DEX] 编译成功: $TargetDex ($dexSize bytes) | $TargetJar ($jarSize bytes)" -ForegroundColor Green
