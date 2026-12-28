# AutoPlay 完整编译与打包指南

本文档指导你如何在 Windows 10/11 (x64) 环境下，从本开源仓库的纯源码出发，**一键编译整个 Android 四架构引擎与纯 Rust 桌面 IDE**，并自动生成与发行版完全一致的开箱即用便携目录 **`dist/AutoPlay-IDE/`**（及可选的 `dist/AutoPlay-IDE-win64.zip`）。

---

## 一、编译环境准备

执行全量编译前，请确保开发机已安装以下基础工具（成品产出后，**最终使用 IDE 的电脑无需安装任何下述环境**）：

| 工具 | 推荐版本 | 用途 | 环境变量 / PATH 要求 |
| :--- | :--- | :--- | :--- |
| **Rust (Cargo)** | 1.85+ (edition 2024) | 编译纯 Rust 桌面 IDE (`AutoPlayIde`) | `cargo` 在 `PATH` 中 |
| **JDK** | JDK 17 或 21 (需含 `javac`/`jar`/`keytool`/`jlink`) | 编译 `autoplay.dex` / `uihost.apk` / APK 模板，并通过 `jlink` 生成便携 JRE | `JAVA_HOME` 或 `javac`/`jlink` 在 `PATH` 中 |
| **Android SDK** | 需安装任一 `platforms/android-34+` 与 `build-tools` | 提供 `android.jar`、`d8`、`aapt2`、`zipalign`、`apksigner` | `ANDROID_HOME`（或默认 `%LOCALAPPDATA%\Android\Sdk`） |
| **Android NDK** | r27d（Clang 18+） | 交叉编译 4 架构 C++ 原生库，并自动裁剪内置便携版 `tools/ndk-clang` | `ANDROID_NDK_HOME`（或位于 `$ANDROID_HOME\ndk\<ver>`） |
| **CMake & Ninja** | CMake 3.22+、Ninja 1.10+ | 构建 Android C++ 原生核心与 7 个功能 `.so` | 在 `PATH` 中（或自动探测 `$ANDROID_HOME\cmake`） |
| **Python 3** | 3.8+ | 打包 Lua SDK 字节码、注入 APK `classes.dex` | `python` 在 `PATH` 中 |
| **MSYS2** | 默认 `C:\msys64` | 仅首次编译 LuaJIT 32/64 位宿主机与 Android 库，以及嵌入 EXE 图标 (`windres`) | 需安装 `mingw-w64-x86_64-gcc` 与 `mingw-w64-i686-gcc` |
| **Git**（可选） | 2.30+ | 自动克隆 LuaJIT 源码（未安装时脚本会自动走 zip 下载） | `git` 在 `PATH` 中 |

> **MSYS2 快捷安装 GCC 命令**（打开 MSYS2 终端执行一次即可）：
> ```bash
> pacman -S --needed mingw-w64-x86_64-gcc mingw-w64-i686-gcc
> ```

### 推荐环境变量配置示例

```powershell
# PowerShell 临时设置（也可写入 Windows 系统环境变量）
$env:ANDROID_HOME     = "C:\Android\Sdk"
$env:ANDROID_NDK_HOME = "C:\Android\Sdk\ndk\27.2.12479018"
$env:JAVA_HOME        = "C:\Program Files\Java\jdk-17"
$env:MSYS2_ROOT       = "C:\msys64"
```

---

## 二、一键全量编译（推荐）

在仓库根目录（`opensource/`）打开 PowerShell 或直接双击 `build.bat`：

```powershell
# 1. 最简方式：自动拉取第三方依赖 + 编译 Android 4 架构 + 编译 IDE + 组装 dist/AutoPlay-IDE/ 与 zip
.\build.bat

# 2. 仅生成 dist/AutoPlay-IDE/ 目录，不生成 zip 压缩包（速度更快）
.\build.ps1 -SkipZip

# 3. 国内网络环境可附加 GitHub 加速前缀自动拉取第三方依赖
.\build.ps1 -GithubPrefix "https://ghfast.top/" -SkipZip
```

构建脚本会自动串联以下 4 个阶段：
1. **`scripts/fetch_deps.ps1`**：自动检查并下载缺失的 4 个第三方组件（LuaJIT v2.1、NCNN Android Shared SDK、Lua Language Server 3.19.4、scrcpy 3.3.1）。
2. **`Android/tools/build_all.ps1`**：
   - 编译 `autoplay.dex`、`autoplay-dex.jar` 与 Android 15+ 浮窗宿主 `autoplay-uihost.apk`；
   - 编译独立 APK 外壳模板 `dist/app-apk/`（`classes.dex` + 精简 `android-res.jar` + 签名密钥）；
   - 编译 LuaJIT 32/64 位宿主机字节码编译器与 4 架构 `libluajit.a` / `libluajit.so`；
   - 交叉编译 4 架构 `libautoplay.so`、`autoplay`、`libautoplay_touch/files/images/https/sys/ppocr/yolo.so`，并同步 `libncnn.so` 与 `libc++_shared.so`。
3. **`cargo build --release`**：在 `AutoPlayIde/` 下编译零警告 Release 版 `autoplay-ide.exe`。
4. **`AutoPlayIde/tools/package_ide.ps1`**：裁剪内置 `ndk-clang`、通过 `jlink` 生成便携 JRE、汇总所有运行时、工具、配置、文档与示例项目，输出完整目录 **`dist/AutoPlay-IDE/`**。

---

## 三、自定义路径与常用增量编译参数

如果工具未配置在环境变量中，或开发调试期间只想增量重编某一部分，可直接传参：

```powershell
# 手动指定本机 SDK / NDK / CMake / Ninja / scrcpy 路径
.\build.ps1 `
    -SdkRoot   "D:\Android\Sdk" `
    -NdkRoot   "D:\Android\android-ndk-r27d" `
    -CmakeExe  "D:\Tools\cmake\bin\cmake.exe" `
    -NinjaExe  "D:\Tools\ninja\ninja.exe" `
    -ScrcpyDir "D:\Tools\scrcpy-win64-v3.3.1" `
    -SkipZip

# 仅编译 arm64-v8a 与 x86_64 两个常用架构（真机 + 模拟器，大幅缩短首次编译耗时）
.\build.ps1 -Abis @("arm64-v8a", "x86_64") -SkipZip

# 仅修改了 AutoPlayIde Rust 源码：跳过依赖下载与 Android 编译，快速更新成品目录
.\build.ps1 -SkipFetch -SkipAndroid -SkipZip

# 仅修改了 Android C++ / Lua 源码：跳过 Java DEX 编译
.\build.ps1 -SkipFetch -SkipDex -SkipZip

# 单独快速启动开发期 IDE（不重新打便携包）
.\AutoPlayIde\tools\dev_ide.ps1 -Rebuild
```

---

## 四、离线手动放置第三方依赖（可选）

如果无法在线访问 GitHub，可手动下载以下 4 个官方开源包并按指定路径解压，然后运行 `.\build.ps1 -SkipFetch`：

| 组件 | 推荐版本 | 放置目录 | 关键校验文件 |
| :--- | :--- | :--- | :--- |
| **LuaJIT** | `v2.1` 分支源码 | `Android/third_party/luajit/` | `src/Makefile` |
| **NCNN Android Shared** | `ncnn-20261020-android-shared.zip` | `Android/third_party/ncnn-android-shared/` | `arm64-v8a/lib/libncnn.so` |
| **Lua Language Server** | `lua-language-server-3.19.4-win32-x64.zip` | `AutoPlayIde/third_party/lua-ls/` | `bin/lua-language-server.exe` |
| **scrcpy (Win64)** | `scrcpy-win64-v3.3.1.zip` | `AutoPlayIde/third_party/scrcpy/` | `scrcpy.exe` & `adb.exe` |

---

## 五、编译产物说明（开箱即用成品目录）

编译完成后，打开 **`dist/AutoPlay-IDE/`** 目录即可直接双击 **`autoplay-ide.exe`** 或 **`启动AutoPlay-IDE.bat`** 运行，完整内容如下：

```text
dist/AutoPlay-IDE/
├── autoplay-ide.exe                 # 纯 Rust GPU 原生 IDE（同时支持 --mcp 外部 AI Agent）
├── 启动AutoPlay-IDE.bat             # 双击启动入口
├── README_开箱即用说明.txt           # 面向最终用户的精简说明
├── config/
│   └── api.json                     # 平台 API 提示与检索配置（支持外部热重载）
├── docs/
│   └── USAGE.md                     # 完整平台 API 文档
├── projects/
│   └── SpotifyMirror/               # 预置示例项目（隐私黑屏点击穿透透视镜像）
├── runtime/
│   ├── arm64-v8a/                   # 含 autoplay + libautoplay.so + 7 个子 .so + libluajit.so + libncnn.so + libc++_shared.so
│   ├── armeabi-v7a/                 # 同上（32 位 ARM）
│   ├── x86_64/                      # 同上（64 位模拟器）
│   ├── x86/                         # 同上（32 位模拟器）
│   ├── dex/                         # autoplay.dex + autoplay-dex.jar + autoplay-uihost.apk
│   ├── aot-runtime/                 # 零虚拟机 AOT C++20 微运行时头文件与解包器源码
│   ├── include/autoplay.h           # 统一后端 C ABI 头文件
│   ├── lua-sdk/autoplay.lua         # 单文件极简 Lua FFI 代理
│   └── models/ppocr/                # PP-OCRv5 & PP-OCRv6 轻量推理模型
└── tools/
    ├── ndk-clang/                   # 自动裁剪的便携版 Android NDK Clang++（4 架构零虚拟机离线 AOT 编译）
    ├── apk-tools/                   # 离线 APK 打包签名套件（aapt2 / zipalign / apksigner / classes.dex / android-res.jar / keystore）
    ├── jre/                         # jlink 裁剪的便携 JRE（目标机免装 Java 即可签名 APK）
    ├── scrcpy/                      # scrcpy 3.3.1 实时投屏 + adb.exe
    ├── lua-ls/                      # Lua Language Server 3.19.4
    └── luajit-host/                 # 32/64 位 LuaJIT 宿主机字节码编译器
```

---

## 六、常见问题排障

1. **提示找不到 `Android SDK` / `Android NDK` / `CMake` / `Ninja`**
   - 请确认已设置 `ANDROID_HOME` 和 `ANDROID_NDK_HOME`，或在调用 `.\build.ps1` 时显式传入 `-SdkRoot`、`-NdkRoot`、`-CmakeExe`、`-NinjaExe`。
2. **编译 LuaJIT 时提示缺少 MSYS2 或 `gcc.exe`**
   - LuaJIT 宿主机 32/64 位交叉构建需要 MSYS2 的 `mingw64/bin/gcc.exe` 与 `mingw32/bin/gcc.exe`；请在 MSYS2 终端执行 `pacman -S --needed mingw-w64-x86_64-gcc mingw-w64-i686-gcc`。
   - LuaJIT 编完一次后会缓存在 `Android/third_party/luajit-prebuilt/` 中，后续增量编译会自动跳过。
3. **编译 `autoplay-ide.exe` 时提示 `windres not found; exe icon was not embedded`**
   - 这只是警告，不影响程序正常编译运行。若需将应用图标内嵌进 `autoplay-ide.exe`，请确保 `C:\msys64\mingw64\bin`（含 `windres.exe`）在 `PATH` 中，或安装 MSYS2 MinGW64 工具链。
4. **未生成 `tools/jre/`**
   - 请确保使用的是 **JDK 17+**（包含 `jlink.exe`，JRE 不含 `jlink`），并将 `%JAVA_HOME%\bin` 加入 `PATH`。
5. **从 GitHub 拉取 `ncnn` / `lua-ls` / `scrcpy` 超时**
   - 使用 `.\build.ps1 -GithubPrefix "https://ghfast.top/"` 指定镜像前缀，或按第四节手动下载解压后执行 `.\build.ps1 -SkipFetch`。
