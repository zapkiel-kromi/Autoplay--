# AutoPlay — Android 自动化引擎与纯 Rust 原生 IDE
# AutoPlay技术交流QQ群:585313113

**AutoPlay** 是一套集 **纯 Rust GPU 原生桌面 IDE（`AutoPlayIde`）** 与 **免 Root / 免无障碍四架构 Android 自动化运行引擎（`Android`）** 于一体的开源自动化开发平台。

编译完成后会自动生成一个**开箱即用的完整便携目录 `dist/AutoPlay-IDE/`**（内置全部 4 架构 Android 运行时、PP-OCRv5/v6 模型、scrcpy 投屏、ADB、Lua Language Server、裁剪版 Android NDK Clang++、离线 APK 签名套件与精简 JRE），复制到任何 Windows 电脑即可直接开发、真机调试与离线打包。

---

## 核心特性

### 1. 纯 Rust 原生桌面 IDE（`AutoPlayIde/`）
- **零 WebView2 / 零 Electron / 零 Node**：基于 `eframe / egui` 原生 GPU 渲染，冷启动瞬开、低内存占用。
- **现代化代码编辑体验**：内置官方 Lua Language Server (LSP)，支持模块/实例类型推导补全、参数签名提示、跳转定义、符号重命名、代码格式化、多标签编辑、`Ctrl + 滚轮` 缩放与外部可热重载的 `config/api.json`。
- **一站式设备调试工作台**：
  - 内置 **scrcpy 实时投屏**、**图色调试助手**（区域框选、单点取色、自定义行列间隔点阵采色、模板找图/找色/比色本地测试、资源包 `.rc` 一键保存）。
  - 内置 **UI 节点调试助手**（支持主屏与虚拟屏节点抓树、画布点选联动定位节点树、找节点条件测试与一键生成 `uiacc` Lua 代码）。
  - 内置 **可视化静态 UI 设计器**（所见即所得排版并自动生成 `.ui` XML 布局代码，附完整静态 UI 使用文档）。
- **AI 助手与 MCP / ACP 生态**：
  - 内置多模型 AI 编程助手（支持 OpenAI / Anthropic / DeepSeek / Gemini / 阿里百炼 / Ollama 等，支持实时看屏多模态理解）。
  - 内置 **42 项标准 MCP 工具 + Resources + Prompts**（`autoplay-ide.exe --mcp`），支持 Cursor、Claude Desktop、Claude Code、Zed、Codex 等外部 AI Agent 直接操控手机、编写并运行调试脚本。
- **双模式离线打包（无需配置本机环境）**：
  - **原生单文件二进制**：支持 **零虚拟机 AOT/VMP 编译（Lua -> C++20 -> 原生 ELF）** 与 LuaJIT 字节码外壳两种模式，支持全量自解压包或热更新薄包（动态拆分 `libc++_shared.so`）。
  - **独立可安装 APK**：离线调用内置 `aapt2` / `zipalign` / `apksigner` + 精简 JRE，一键打包带悬浮球激活界面的独立 Android APK。

### 2. 四层解耦 Android 自动化引擎（`Android/`）
- **免 Root / 免无障碍系统级执行**：支持 ADB / Shizuku（`uid=2000`）与 Root（`uid=0`）双模式，覆盖 `arm64-v8a`、`armeabi-v7a`、`x86_64`、`x86` 全四架构及 Android 7 ~ Android 15+。
- **统一纯 C ABI 后端 `libautoplay.so`**：全业务下沉与统一句柄池管理，提供 `ap_invoke` / `ap_invoke_obj` 通用分派接口（`include/autoplay.h`），Lua 前端仅为单文件极简动态代理（`lua-sdk/autoplay.lua`），便于扩展任意脚本语言。
- **模块化原生 C++ 子库群**：
  - `libautoplay_touch.so`：底层 `uinput` / `uhid` 硬件级触控注入。
  - `libautoplay_images.so`：AMediaCodec H.264 零拷贝截屏、找图、多点找色/比色（零 OpenCV 依赖）。
  - `libautoplay_ppocr.so` / `libautoplay_yolo.so`：基于共享 `libncnn.so` 的端侧离线 OCR（内置 PP-OCRv5 / PP-OCRv6 模型）与 YOLOv5/v8 目标检测。
  - `libautoplay_files.so` / `libautoplay_https.so` / `libautoplay_sys.so`：原生文件、BoringSSL HTTPS 与系统进程工具。
- **原生 UI 与虚拟屏引擎**：
  - Java 系统级 `autoplay.dex` + Android 15+ 轻量化悬浮窗宿主 `autoplay-uihost.apk`。
  - 支持 XML 声明式静态界面（`.ui`）、单层矢量点击穿透画布（`hud.DrawCanvas`）、全量极速节点快照（`uiacc.Snapshot`）以及独立虚拟屏创建与画面预览。

---

## 目录结构

```text
opensource/
├── README.md                           # 项目简介（本文件）
├── BUILD.md                            # 详细环境准备与编译构建指南
├── LICENSE                             # MIT 开源协议及第三方组件声明
├── build.bat / build.ps1               # 一键全量编译并输出开箱即用 dist/AutoPlay-IDE/
├── scripts/
│   └── fetch_deps.ps1                  # 自动拉取第三方依赖（LuaJIT / NCNN / LuaLS / scrcpy）
├── Android/                            # Android 四架构引擎源码
│   ├── ARCHITECTURE_GUIDE.md           # Android 端四层架构完整源码教学文档
│   ├── runtime/
│   │   ├── core/                       # 统一后端 libautoplay.so (ap_invoke / xml_ui / dex_bridge)
│   │   ├── shell-cpp/                  # 轻量 LuaJIT 外壳与多线程并发原语
│   │   ├── lua-sdk/                    # 单文件极简 Lua FFI 代理 (autoplay.lua)
│   │   ├── aot-runtime/                # 零虚拟机 AOT C++20 微运行时
│   │   ├── native/                     # 7 个独立原生 .so (touch/files/images/https/sys/ppocr/yolo)
│   │   ├── engine-java/                # Java 系统引擎 -> autoplay.dex
│   │   ├── uihost-apk/                 # Android 15+ 悬浮窗宿主 APK 源码
│   │   └── app-apk/                    # 独立打包 APK 外壳模板源码
│   ├── assets/ppocr/                   # 内置 PP-OCRv5 / PP-OCRv6 推理模型
│   ├── scripts/                        # 示例脚本（含带顶部停止按钮的隐私黑屏透视脚本）
│   └── tools/                          # 模块化构建与推送脚本
├── AutoPlayIde/                        # 纯 Rust 原生桌面 IDE 源码
│   ├── Cargo.toml / Cargo.lock / build.rs
│   ├── src/                            # 编辑器、LSP、设备调试、可视化 UI、AI 助手、MCP、打包器
│   ├── assets/                         # 应用图标与 Logo
│   ├── config/api.json                 # 平台 API 索引配置
│   ├── docs/USAGE.md                   # 完整 Lua API 参考手册
│   └── tools/                          # 开发启动与一体化便携包组装脚本
└── examples/                           # 内置示例项目（编译时自动打入成品目录 projects/）
    └── SpotifyMirror/                  # 隐私黑屏点击穿透透视镜像示例
```

---

## 快速编译（一键产出开箱即用目录）

在已安装基础编译环境（Rust、JDK 17+、Android SDK/NDK、CMake/Ninja、Python 3、MSYS2）的 Windows 电脑上，直接运行根目录脚本：

```powershell
# 一键拉取第三方依赖 + 编译 Android 四架构引擎 + 编译 Rust IDE + 组装开箱即用目录
.\build.bat
```

或使用 PowerShell 传递自定义参数（国内环境可附加 `-GithubPrefix` 加速下载依赖）：

```powershell
.\build.ps1 -SkipZip
```

构建成功后，在 **`dist/AutoPlay-IDE/`** 中即可得到完整、独立、可直接分发的开箱即用开发环境：

```text
dist/AutoPlay-IDE/
├── autoplay-ide.exe            # 纯 Rust IDE 主程序
├── 启动AutoPlay-IDE.bat        # 便捷启动脚本
├── config/api.json             # 平台 API 配置
├── docs/USAGE.md               # 平台使用文档
├── projects/SpotifyMirror/     # 示例项目
├── runtime/                    # 4 架构 .so / autoplay / dex / uihost.apk / PP-OCR 模型 / aot-runtime
└── tools/                      # 内置 scrcpy+adb / lua-ls / luajit-host / ndk-clang / apk-tools / jre
```

> 详细的环境配置、离线依赖放置、增量编译参数与排障指南，请参阅 **[BUILD.md](BUILD.md)**。

---

## 延伸阅读

- **[BUILD.md](BUILD.md)** — 保姆级编译环境搭建与全量/增量构建说明
- **[AutoPlayIde/docs/USAGE.md](AutoPlayIde/docs/USAGE.md)** — AutoPlay 全模块 Lua API 与静态 UI 完整开发手册
- **[Android/ARCHITECTURE_GUIDE.md](Android/ARCHITECTURE_GUIDE.md)** — Android 端 `libautoplay.so` / DEX / APK 四层解耦架构教学指南

---

## 开源协议与致谢

本项目核心源码采用 **[MIT License](LICENSE)** 开源。

本项目在构建与运行中集成了以下优秀开源项目（均遵循各自开源许可协议）：
- [LuaJIT](https://luajit.org/) (MIT)
- [Tencent NCNN](https://github.com/Tencent/ncnn) (BSD-3-Clause)
- [PaddleOCR](https://github.com/PaddlePaddle/PaddleOCR) (Apache-2.0)
- [Lua Language Server](https://github.com/LuaLS/lua-language-server) (MIT)
- [scrcpy](https://github.com/Genymobile/scrcpy) (Apache-2.0)
- [egui / eframe](https://github.com/emilk/egui) (MIT / Apache-2.0)
