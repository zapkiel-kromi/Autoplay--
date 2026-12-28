# AutoPlay Android 端完整架构与源码学习指南

本文档面向希望**彻底掌握 Android 自动化平台底层原理**的开发者，结合 AutoPlay 当前仓库的真实源码，逐层拆解 **统一全功能后端 `libautoplay.so`（含 `ap_invoke` 通用分派引擎、统一句柄池、C++ 原生 XML `.ui` 引擎）、Java DEX 系统引擎、原生 C++ 子库群、单文件极简 Lua 代理 `autoplay.lua` 与独立外壳 APK** 是如何从零构建、彻底解耦并在手机上稳定运行的。

---

## 一、全局全景：终极前后端解耦的四层架构

Android 普通 App 运行在严格的沙盒（`untrusted_app`）中，既不能跨应用注入触控，也无法直接读取其他 App 的界面节点。AutoPlay 采用 **“全业务下沉 `libautoplay.so` + 通用动态分派协议 + 高权限系统引擎 + 可选外壳 APK”** 架构，在 **免 Root（ADB / Shizuku 激活，`uid=2000`）** 或 **Root（`uid=0`）** 下获得完整系统级自动化能力。

```mermaid
flowchart TD
    subgraph L4["外层管控：独立外壳 APK (可选，面向最终用户)"]
        APK["MainActivity / FloatingBallService\n(普通 App 进程: 激活引导 / 悬浮球 / 日志窗)"]
        DAEMON["ShellDaemon (app_process 守护进程)\nuid=2000(shell) 或 uid=0(root)\n127.0.0.1 TCP + Token 鉴权"]
        APK <-->|"ShellClient (Local Socket)"| DAEMON
    end

    subgraph L3["前端层：极薄通用动态代理（零业务代码、零 C++ 绑定）"]
        LUA_SHELL["极简 Lua 启动器 (runtime/shell-cpp/)\n仅 5 个文件: main + bundle_extractor + lua_thread"]
        LUA_PROXY["单文件通用 Lua 代理 (runtime/lua-sdk/autoplay.lua)\n约 390 行（编译后 18 KB 字节码）\n__index 动态转发 -> ap_invoke / ap_invoke_obj"]
        OTHER["未来任意语言前端 (Python / JS / Go / Rust)\n仅需 30~60 行薄代理对接 ap_invoke 即可复用全部 15 个模块"]
        LUA_SHELL --> LUA_PROXY
    end

    subgraph L2["统一全功能后端：libautoplay.so (runtime/core/)"]
        CORE["libautoplay.so (零 LuaJIT 依赖，纯 C ABI: include/autoplay.h)\n1. 通用分派入口: ap_invoke / ap_invoke_obj / ap_release_handle / ap_list_api_json\n2. 全部 15 个模块业务 + C++ 原生 XML .ui 布局引擎 (xml_ui.cpp)\n3. 线程安全统一句柄池 (image / ppocr / yolo / uiacc / uiobj / hud / vdisplay / uilayout)\n4. 托管 DexBridge (fork + 匿名管道) 与 H.264 截屏流自动编排\n5. 按需懒加载全部子 .so + 严格逆序安全卸载 (ap_core_shutdown)"]
    end

    subgraph L1A["原生能力子库群 (runtime/native/*)"]
        SO_TOUCH["libautoplay_touch.so\nuinput / uhid 硬件级防检测触控"]
        SO_IMG["libautoplay_images.so\nAMediaCodec H.264 硬解 / 找色 / 找图"]
        SO_AI["libautoplay_ppocr.so / yolo.so\n+ libncnn.so (共享 AI 推理底座)"]
        SO_MISC["libautoplay_files.so / https.so / sys.so\n文件 / TLS 网络 / 进程监控"]
    end

    subgraph L1B["Java 系统引擎层 (engine-java + uihost-apk)"]
        DEX["app_process 运行 autoplay.dex\nStdioBridgeServer (管道 RPC)"]
        ENG["Touch / Key / UiAcc / ScreenStream\nApp / Device / VDisplay / Media\nNativeUiEngine + FlatUi + HudManager"]
        UIHOST["autoplay-uihost.apk (v12)\nAndroid 15+ / 厂商 ROM 浮窗宿主代理"]
        DEX --> ENG
        ENG -.->|"Local TCP + 128-bit Token"| UIHOST
    end

    DAEMON -->|"execve 启停"| LUA_SHELL
    LUA_PROXY -->|"ap_invoke / ap_invoke_obj"| CORE
    OTHER -.->|"ap_invoke / ap_invoke_obj"| CORE
    CORE -->|"按需 dlopen / dlsym"| SO_TOUCH
    CORE -->|"按需 dlopen / dlsym"| SO_IMG
    CORE -->|"按需 dlopen / dlsym"| SO_AI
    CORE -->|"按需 dlopen / dlsym"| SO_MISC
    CORE <-->|"匿名管道 stdin/stdout\n文本协议 + 同生共死"| DEX
    ENG -.->|"127.0.0.1 H.264 TCP 流"| SO_IMG
```

### 核心设计原则：为什么把全部业务都下沉到 `libautoplay.so`？
1. **增加新前端语言不再重复写封装层**：
   - 过去每个语言前端需要自己维护 18 个封装文件（几千行参数拼装、DEX 命令格式化、XML 解析与对象句柄包装）。
   - 现在所有 15 个模块（`motion` / `device` / `app` / `files` / `https` / `system` / `utils` / `media` / `images` / `ppocr` / `yolo` / `uiacc` / `hud` / `vdisplay` / `ui`）的业务逻辑、XML `.ui` 布局解析器与对象句柄池**全部沉淀在 `libautoplay.so` 内部**，统一通过 4 个极简通用入口暴露：
     - `ap_invoke(module, method, args_json, &out_json, &out_len)`
     - `ap_invoke_obj(kind, handle_id, method, args_json, &out_json, &out_len)`
     - `ap_release_handle(kind, handle_id)`
     - `ap_list_api_json()`
   - Lua 前端从 18 个文件（~2,200 行）精简为 **1 个通用代理文件 `autoplay.lua`**（~390 行，编译后仅 18 KB 字节码）；未来接入 Python / JS 等语言时，**无需再手写任何模块封装**，30~60 行动态代理即可直接复用全部能力。
2. **为什么 Java DEX 与 C++ `.so` 并存？**
   - Android 系统能力（`InputManager`、`UiAutomation`、`SurfaceControl`、`WindowManager` 等）只对 Java Framework 层稳定暴露，放在 `app_process` 跑 DEX 兼容性最佳；
   - 像素找图找色、H.264 硬解、NCNN 深度学习（OCR/YOLO）、`/dev/uinput` 硬件触控需要极致性能与零 GC 延迟，放在 C++ `.so` 中由 `libautoplay.so` 按需懒加载。
3. **为什么不把全部 `.so` 静态打包成一个巨型文件？**
   - 外置 `.so` 按需 `dlopen`：脚本不用 OCR 就不会加载 `libncnn.so`，内存与包体极小；同时支持热更新（不勾选嵌入依赖时仅打包脚本，复用设备上已同步的 `libautoplay.so`、`autoplay.dex` 和子 `.so`）。

---

## 二、统一全功能后端：`libautoplay.so` (`Android/runtime/core/`)

`libautoplay.so` 是整个 Android 端的**唯一后端总引擎**，**零 LuaJIT 依赖**，编译为 4 个架构（`arm64-v8a` ~747 KB、`armeabi-v7a` ~481 KB、`x86_64` ~768 KB、`x86` ~804 KB）。

### 2.1 源码结构
| 文件 | 职责 |
| --- | --- |
| [include/autoplay.h](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/include/autoplay.h) | 唯一对外纯 C ABI 头文件（同时导出至 `Android/dist/include/autoplay.h`），含通用动态分派入口与强类型直调 C API |
| [src/ap_invoke.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/ap_invoke.cpp) | **通用分派引擎 + 线程安全统一句柄池**：实现全部 15 个模块与 8 类对象句柄（`image`/`ppocr`/`yolo`/`uiacc`/`uiobj`/`hud`/`vdisplay`/`uilayout`）的完整路由与二进制 `$b64` 编解码 |
| [src/xml_ui.h](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/xml_ui.h) / [src/xml_ui.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/xml_ui.cpp) | **C++ 原生 XML `.ui` 布局引擎**：零第三方依赖解析 `.ui`/`.xml` 文件，自动编译为单条 `NUI_FLAT_BATCH` 原子指令，提取控件映射表与内联事件 |
| [src/mini_json.h](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/mini_json.h) | 无异常零依赖 C++17 JSON 解析与序列化器（支持完整 UTF-8 与代理对） |
| [src/autoplay_core.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/autoplay_core.cpp) | 统一生命周期、DEX RPC 入口、7 大子库懒加载器、H.264 流自动编排、Base64 编解码与逆序安全卸载 |
| [src/dex_bridge.h](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/dex_bridge.h) / [dex_bridge.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/dex_bridge.cpp) | 负责 `fork + execl` 拉起 `app_process` 并维护线程安全双向匿名管道 |
| [src/runtime_paths.h](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/runtime_paths.h) | 统一按 `AUTOPLAY_RUNTIME_DIR`（默认 `/data/local/tmp/autoplay/`）解析 `.so` / `.dex` / `.apk` 路径 |
| [src/ncnn_loader.h](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/ncnn_loader.h) | 以 `RTLD_GLOBAL` 预加载共享推理底座 `libncnn.so`，供 `ppocr` 与 `yolo` 复用 |

### 2.2 通用动态分派协议（`ap_invoke` / `ap_invoke_obj`）
前端语言只需遵循一套极简 JSON 约定即可调用全部 15 个模块与对象方法：
- **请求参数**：JSON 数组 `"[arg1, arg2, ...]"`（支持 `null` 占位保序）。
- **返回包**：成功返回 `{"ok":true,"r":[ret1, ret2, ...]}`，失败返回 `{"ok":false,"err":"..."}`（内存由 `ap_core_free()` 释放）。
- **对象句柄**：后端统一分配自增 ID 并序列化为 `{"$h":"<kind>","id":<int64>}`；前端用弱引用表缓存并挂载语言级 GC 钩子，对象回收时调用 `ap_release_handle(kind, id)` 自动释放底层资源。
- **二进制安全**：含 `\0` 或非 UTF-8 字节流（如 `files.ReadBytes`、PNG 字节、图标字节）自动以 `{"$b64":"..."}` 往返传输，零数据损坏。
- **静态常量预热**：`motion`（`KEYCODE_*`）与 `device`（机型/API/品牌等静态只读属性）通过 `ap_invoke(mod, "$constants", "[]")` 启动时一次性拉取，后续属性读取零 RPC 开销。

### 2.3 进程退出稳定性设计（防段错误）
- 所有跨线程互斥锁与子库容器均采用 **Immortal 单例**（堆上分配不参与静态析构），彻底避免进程退出时 `pthread_mutex_lock called on a destroyed mutex` 崩溃。
- `ap_core_shutdown()` 按严格逆序释放全部资源：
  `HandlePool (ap::shutdownInvokeHandles) → YOLO → PPOCR → NCNN → HTTPS → Images (断开 AMediaCodec) → Files → Touch → DexBridge (发 QUIT + 关管道) → Sys`。

---

## 三、Java 系统引擎层 (`runtime/engine-java/` & `uihost-apk/`)

### 3.1 `app_process` 独立运行与“同生共死”管道协议
`DexBridge` 在 `libautoplay.so` 内通过 `pipe()` + `fork()` + `prctl(PR_SET_PDEATHSIG, SIGTERM)` 拉起：

```bash
CLASSPATH=/data/local/tmp/autoplay/autoplay.dex \
  /system/bin/app_process / com.autoplay.engine.Main --stdio
```

- **stdin（C++ → Java）**：单行文本指令，如 `CLICK 540 960 0 0`、`UI_FIND {...}`、`NUI_FLAT_BATCH [...]`。
- **stdout（Java → C++）**：严格仅输出协议行——启动就绪行 `READY <backend> <dexPid> <sdkInt>`，每条命令回复 `OK [payload]` 或 `ERR <reason>`。
- **stderr**：所有 Java 日志输出至此，绝不污染 `stdout` 协议流。
- **同生共死**：当宿主进程正常退出、崩溃或被 `kill -9` 强杀时，管道写端由内核关闭，Java 侧 `BufferedReader.readLine()` 毫秒级收到 `EOF`，立即释放所有残留触点、销毁浮窗、停止录屏并退出 JVM。

### 3.2 模块职责地图
| 文件 | 核心职责 | 底层 Android 机制 |
| --- | --- | --- |
| [Main.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/Main.java) | 引擎入口，主线程 `Looper` 初始化与退出钩子 | `Looper.prepareMainLooper()` |
| [StdioBridgeServer.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/server/StdioBridgeServer.java) | 管道 RPC 总网关，路由全部命令并在浮窗受限时自动切 `UiHostProxy` | 管道单行协议 |
| `TouchEngine` / `KeyEngine` / `InputInjector` / `SystemActionEngine` | 触摸注入、按键、返回/桌面/通知栏等全局动作 | 反射 `InputManager.injectInputEvent` + `UiAutomation` |
| [UiAccEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/UiAccEngine.java) | 免无障碍节点检索、输入框防缓存过期（`clearCache` + `refresh` + `snapshot` 模式） | `UiAutomationConnection` + `AccessibilityNodeInfo` |
| [ScreenStreamEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/stream/ScreenStreamEngine.java) | 实时 H.264 屏幕流（本地 Hub 供 C++ 找图 + 局域网投屏/推流） | `SurfaceControl` / `VirtualDisplay` + `MediaCodec` |
| [VDisplayEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/vdisplay/VDisplayEngine.java) | 虚拟屏幕创建、后台启动 App、触摸回调拦截 | `DisplayManager.createVirtualDisplay` |
| [AppEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/app/AppEngine.java) / [DeviceEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/device/DeviceEngine.java) / [MediaEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/media/MediaEngine.java) | 应用管理、静默安装、设备硬件状态、音频播放与短信 | `ActivityManager` / `PackageManager` / `AudioManager` |
| [NativeUiEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/NativeUiEngine.java) | 精简 UI 宿主内核：Shell Context 修复、主线程调度、Toast、事件队列与三大子管理器分发 | `ActivityThread.systemMain()` + `SafeContentResolver` |
| [FlatUiManager.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/FlatUiManager.java) | 扁平函数式 & XML `.ui` 悬浮窗渲染（支持 `NUI_FLAT_BATCH` 原子批处理、TabView、TableView、WebView） | `WindowManager` 原生控件树 |
| [HudManager.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/HudManager.java) | 点击穿透多实例 HUD + 全屏硬件 Canvas 透视画布（`NUI_HUD_CANVAS`） | `FLAG_NOT_TOUCHABLE` 透明窗口 |
| [UiHostProxy.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/UiHostProxy.java) & [UiHostService.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/uihost-apk/src/main/java/com/autoplay/uihost/UiHostService.java) | **Android 15+ 及厂商 ROM 浮窗代理**：自动安装 `com.autoplay.uihost` (v12)、`appops` 授悬浮窗权、本机随机端口 + 128-bit Token 反向握手转发全部 `NUI_*` 命令 | 独立轻量 Service APK |

---

## 四、原生能力子库群 (`Android/runtime/native/*`)

所有子库均使用纯 C++17 + NDK 编译，导出纯 `extern "C"` 符号，**由 `libautoplay.so` 按需懒加载**：

| 动态库 | 源码目录 | 核心实现 |
| --- | --- | --- |
| `libautoplay_touch.so` | `runtime/native/touch/` | `/dev/uinput` 与 `/dev/uhid` 内核级虚拟触摸屏驱动 + 贝塞尔拟人轨迹 |
| `libautoplay_images.so` | `runtime/native/images/` | `AMediaCodec` 后台线程零拷贝 H.264 解码、多点找色、无 OpenCV 金字塔模板找图、PNG/JPEG 编解码与图像滤波 |
| `libautoplay_files.so` | `runtime/native/files/` | 二进制安全文件读写、递归目录、MD5 |
| `libautoplay_https.so` | `runtime/native/https/` | 原生 HTTP/HTTPS（动态加载系统 BoringSSL TLS）、Multipart 上传、Gzip 解压 |
| `libautoplay_sys.so` | `runtime/native/sys/` | `/proc` 进程 PID/CPU/内存采样、Shell 执行、真随机、Android Logcat、Root 开机自启 |
| `libncnn.so` | `third_party/ncnn-android-shared/` | 共享 FP16 神经网络推理底座（`RTLD_GLOBAL`） |
| `libautoplay_ppocr.so` | `runtime/native/ppocr/` | PP-OCRv5 / PP-OCRv6 文本检测 + 识别（支持 `colorStr` 偏色过滤，直接零拷贝读取 `ApImageHandle` 像素） |
| `libautoplay_yolo.so` | `runtime/native/yolo/` | YOLOv5 / YOLOv8 目标检测 + NMS（直接零拷贝读取截屏像素） |

> **高频截屏零拷贝链路**：脚本调用 `images.FindMultiColors` / `ocr:Ocr` / `yolo:Detect` 时，图像像素**绝不经过文本管道**——DEX 侧 `ScreenStreamEngine` 持续把屏幕编码成 H.264 推到本地 `127.0.0.1` TCP，C++ 侧 `libautoplay_images.so` 用 `AMediaCodec` 实时解码并更新最新帧指针，所有找色、找图和 AI 推理直接读取这块内存完成计算。

---

## 五、前端语言层：极简 Lua 代理与多语言扩展范式

### 5.1 极简 Lua 启动器 (`Android/runtime/shell-cpp/`)
整个 `shell-cpp/src/` 仅保留 **5 个文件**：
- [main.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/shell-cpp/src/main.cpp)：自解压 `APBK0001` → 定位/释放并 `dlopen("libautoplay.so")` → 初始化 DEX → 创建 LuaJIT VM → 加载内嵌的单文件 `autoplay.lua` 字节码 → 执行用户脚本 → 安全回收。
- `bundle_extractor.h/.cpp`：解析二进制尾部 `APBK0001` 资源包并基于 CRC32 增量缓存到 `/data/local/tmp/autoplay/`。
- `lua_thread.h/.cpp`：多线程隔离 VM 调度器（`thread.start` / `Lock` / `Channel` / 中断感知 `sleep`），子线程复用同一份 `autoplay.lua` 字节码，共享同一个线程安全的 `libautoplay.so` 单例。

### 5.2 单文件通用 Lua 代理 ([Android/runtime/lua-sdk/autoplay.lua](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/lua-sdk/autoplay.lua))
整个 Lua SDK 只有 **1 个文件**（编译字节码仅 18 KB）：
- `ffi.cdef` 仅声明 **13 个** C 函数（核心生命周期 + `ap_invoke` / `ap_invoke_obj` / `ap_release_handle` / `ap_list_api_json` + Base64 编解码）。
- 启动时读取 `ap_list_api_json()`，用统一 `__index` 元表动态注册全部 15 个全局模块。
- 所有 8 类对象句柄共用一个 `HandleMT` + 弱引用缓存（保证 `uiacc:Visible(true)` 等链式调用不重复触发 GC 释放）+ `ffi.gc` 自动归还底层句柄。
- 仅在 Lua 侧保留与 Lua 虚拟机强绑定的薄层：本地闭包事件派发（`ui` / `vdisplay` / `images` 回调）、事件泵 `sleep`、`utils.Alert` / `InputAlert` 与 `jsonLib`。
- **可脱离外壳独立运行**：构建时自动导出至 `Android/dist/lua-sdk/autoplay.lua`，任意外部 `luajit` 直接 `require("autoplay")` 即可使用全部能力。

### 5.3 XML 声明式界面引擎（`.ui` 文件，C++ 原生实现于 [xml_ui.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/xml_ui.cpp)）
除了传统的扁平函数式 `ui.newLayout` / `ui.addButton` 外，XML `.ui` 引擎已完全内置于 `libautoplay.so`，所有语言前端共享同一套解析与渲染能力：
1. 新建项目时 IDE 自动在 `界面/界面.ui` 生成标准 XML 布局，编辑器提供专用 XML 语法高亮，调试和打包时自动同步至运行目录 `./ui/`。
2. 四步闭环：
   - **加载**：`local page, err = ui.load("界面.ui")`（自动按当前路径 → `./ui/` → `./界面/` 查找，在 C++ 内一次性编译为单条 `NUI_FLAT_BATCH` 下发构建）。
   - **添加方法**：支持单控件 `page:onClick("btn_start", fn)` / `page:onChange("cb_auto", fn)` / `page:onClose(fn)` / `page:onBack(fn)`，也支持 `page:bind({ btn_start = fn1, cb_auto = fn2 })` 智能批量绑定，同时支持在 XML 标签里直接写 `onClick="全局函数名"`。
   - **展示**：`page:show()`（省略参数自动沿用 XML 根标签的 `showTitle` / `showBottom` / `x` / `y`）；`sleep(ms)` 自动切片轮询事件并实时派发回调。
   - **销毁**：`page:destroy()`（或 `ui.destroy(page)`）销毁原生浮窗并自动注销该布局所有控件的回调。

### 5.4 未来接入 Python / JS 等其他语言（约 30 行即可对接全部 15 个模块）
以 Python `ctypes` 为例，接入 `libautoplay.so` 无需写任何模块封装：

```python
import ctypes, json

lib = ctypes.CDLL("/data/local/tmp/autoplay/libautoplay.so")
lib.ap_core_init(None, None)

def invoke(mod, method, *args):
    out, out_len = ctypes.c_char_p(), ctypes.c_size_t()
    lib.ap_invoke(mod.encode(), method.encode(), json.dumps(args).encode(),
                  ctypes.byref(out), ctypes.byref(out_len))
    resp = json.loads(ctypes.string_at(out, out_len.value))
    lib.ap_core_free(out)
    if not resp["ok"]:
        raise RuntimeError(resp["err"])
    return resp["r"][0] if len(resp["r"]) == 1 else tuple(resp["r"])

class ModuleProxy:
    def __init__(self, name): self._name = name
    def __getattr__(self, method): return lambda *a: invoke(self._name, method, *a)

motion, device, ui = ModuleProxy("motion"), ModuleProxy("device"), ModuleProxy("ui")
print(device.GetDisplayInfo(0))
motion.Click(540, 960)
```

---

## 六、打包形态与构建命令

### 6.1 三种产物形态与调试工作流
| 形态 | 构成 | 适用场景 |
| --- | --- | --- |
| **IDE 调试（同步资源 + 秒级运行）** | 首次点击顶部 **「同步资源」** 一次性推送 `autoplay`、`autoplay.dex`、`autoplay-uihost.apk`、全部平台 `.so` 与 OCR 模型到 `/data/local/tmp/autoplay/`；之后每次点击 **「运行项目」** 仅推送脚本/界面/资源并直接启动 | 日常真机/模拟器高频改代码调试，秒级启动 |
| **完整单文件二进制** | 轻量 `autoplay` 基础壳 + `APBK0001`（内含 `libautoplay.so`、`autoplay.dex`、`autoplay-uihost.apk`、按需检测的子 `.so`、字节码脚本、`.ui` 与资源；零重复内嵌） | 推一个文件到任意安卓设备直接独立运行 |
| **热更新精简二进制** | 轻量 `autoplay` 基础壳 + `APBK0001`（仅含项目脚本/界面/资源，不嵌入 DEX / APK / `.so`） | 首次部署完整版后，日常逻辑更新仅下发极小体积文件 |
| **独立用户外壳 APK（`app-apk`）** | 定制包名/图标/应用名的标准 APK + 内嵌多架构二进制 + `ShellDaemon`（ADB/Root 激活）+ 悬浮球与日志窗 | 分发给不懂命令行的最终用户安装使用 |

### 6.2 `APBK0001` 尾部自解压格式
IDE 打包时无需重编 C++，直接把压缩混淆后的文件表与 32 字节魔数脚标（`APBK0001` + 偏移 + 清单长度）追加到轻量 `autoplay` ELF 尾部。运行启动时 `bundle_extractor.cpp` 校验每项文件的 CRC32 与 `extract_cache.txt`，未变更文件零写入直接跳过。

### 6.3 常用构建脚本（`Android/tools/`）
```powershell
# 1. 仅重编 Java DEX 系统引擎
powershell -NoProfile -ExecutionPolicy Bypass -File .\Android\tools\build_dex.ps1

# 2. 仅重编 Android 15+ 悬浮窗宿主 APK (com.autoplay.uihost)
powershell -NoProfile -ExecutionPolicy Bypass -File .\Android\tools\build_uihost_apk.ps1

# 3. 全量构建 4 架构（libautoplay.so + libluajit.so + 唯一轻量 autoplay + 7 大子 .so + 导出 autoplay.h 与 autoplay.lua）
powershell -NoProfile -ExecutionPolicy Bypass -File .\Android\tools\build_all.ps1

# 4. 跳过 Java，仅快速增量重编 C++ / 极简 Lua 代理（开发期常用）
powershell -NoProfile -ExecutionPolicy Bypass -File .\Android\tools\build_all.ps1 -SkipDex

# 5. 一键同步运行环境并运行脚本调试
powershell -NoProfile -ExecutionPolicy Bypass -File .\Android\tools\run_shell.ps1
```

---

## 七、推荐源码阅读顺序

如果你想沿着真实调用链把整个项目彻底读通，建议按以下 6 步阅读：
1. **统一 C ABI 契约**：先读 [Android/runtime/core/include/autoplay.h](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/include/autoplay.h) —— 看清 `ap_invoke` 通用分派入口与底层全部能力边界。
2. **后端总控与通用分派引擎**：读 [Android/runtime/core/src/ap_invoke.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/ap_invoke.cpp)、[xml_ui.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/xml_ui.cpp) 与 [autoplay_core.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/core/src/autoplay_core.cpp) —— 理解 15 大模块分派、统一句柄池、C++ XML 布局编译、子 `.so` 懒加载与匿名管道 RPC。
3. **极简外壳启动流程**：读 [Android/runtime/shell-cpp/src/main.cpp](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/shell-cpp/src/main.cpp) —— 理解自解压、`dlopen("libautoplay.so")`、加载单文件 `autoplay.lua` 与安全退出清理。
4. **单文件极简 Lua 代理**：读 [Android/runtime/lua-sdk/autoplay.lua](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/lua-sdk/autoplay.lua) —— 理解如何仅用 1 个文件动态转发全部 15 个模块与 8 类对象句柄。
5. **Java DEX 引擎与浮窗宿主**：读 [StdioBridgeServer.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/server/StdioBridgeServer.java)、[UiAccEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/UiAccEngine.java)、[NativeUiEngine.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/NativeUiEngine.java) 与 [UiHostProxy.java](file:///c:/Users/FeiASSS/Desktop/work/autoplay/Android/runtime/engine-java/src/main/java/com/autoplay/engine/ui/UiHostProxy.java)。
6. **IDE 调试与离线打包链路**：读 [AutoPlayIde/src/core/runner.rs](file:///c:/Users/FeiASSS/Desktop/work/autoplay/AutoPlayIde/src/core/runner.rs) 与 [packager.rs](file:///c:/Users/FeiASSS/Desktop/work/autoplay/AutoPlayIde/src/core/packager.rs)。
