# AutoPlay 完整使用说明手册

AutoPlay 是一套基于 **Java DEX 系统引擎 + C++ 单文件外壳 + LuaJIT 2.1（含 FFI）** 的 Android 自动化框架：
* **免开启 App 无障碍服务**：点击、滑动、按键直接走 `InputManagerGlobal` / `InputManager`；节点定位通过 shell 权限 `UiAutomation` 按需连接（不干扰手机已有的无障碍应用）。
* **单文件跨架构分发**：构建产物为自包含 ELF 可执行文件（内嵌 LuaJIT 字节码与 DEX），支持 **`arm64-v8a`、`armeabi-v7a`、`x86_64`、`x86`** 全 4 大 ABI。
* **进程同生共死 + 磁盘零残留**：外壳退出或被 `kill -9` 强杀时，DEX 子进程通过内核 `PR_SET_PDEATHSIG` 与管道 EOF 双保险瞬间退出，临时 DEX 握手后即刻删除。

---

## 一、快速上手

### 1. 编写你的 Lua 脚本
打开 [lua/main.lua](../lua/main.lua)，直接写业务逻辑（所有触控与按键函数均已注入全局，**无需写 `motion.` 前缀**，也兼容 `motion.*`）：

```lua
-- 1. 节点查找与点击
local acc = uiacc.New(0)
local btn = acc:Text("同意并继续"):Visible(true):WaitFor(5000)
if btn then
    btn:ClickCenter()
end

-- 2. 自然贝塞尔滑动与多指触控
Swipe2(360, 1000, 360, 300, 400, 0, 0)
sleep(300)
Home(0)

-- 3. 释放节点服务资源
uiacc.Release()
```

### 2. 编译打包单文件外壳
```powershell
# 全量构建（编译 Java DEX + 打包全部 4 大 ABI 单文件外壳到 Android/dist/）
.\Android\tools\build_all.ps1
# 或直接运行根目录 build.bat

# 只改了 Lua 脚本时（跳过 Java 编译，几秒完成）：
.\Android\tools\build_all.ps1 -SkipDex

# 只构建单个 ABI（如 64 位模拟器调试）：
.\Android\tools\build_all.ps1 -Abis x86_64 -SkipDex
```

产物目录 `Android/dist/`：
* `Android/dist/arm64-v8a/autoplay` — 64 位 ARM 真机
* `Android/dist/armeabi-v7a/autoplay` — 32 位 ARM 真机
* `Android/dist/x86_64/autoplay` — 64 位 PC 模拟器
* `Android/dist/x86/autoplay` — 32 位 PC 模拟器
* `Android/dist/dex/autoplay.dex` — 独立 Java 引擎 DEX

### 3. 推送到设备运行
```powershell
# 自动识别连接设备 ABI，一键推送并运行
.\Android\tools\run_shell.ps1
```

开发期无需每次重编外壳，可推送外部 `.lua` 脚本临时覆盖执行：
```powershell
adb push lua/main.lua /data/local/tmp/autoplay/debug/dev.lua
adb shell "/data/local/tmp/autoplay/debug/autoplay --script /data/local/tmp/autoplay/debug/dev.lua"
```

---

## 二、触控与按键 API（全局直接调用）

> 所有触控与按键函数均返回 `(ok, info_or_err)`：`ok` 为 `boolean`，失败时第二个返回值为错误原因字符串。  
> `fingerID` 取值范围 **`0 ~ 9`**（默认 `0`）；`displayId` 默认 `0`（`0` 主屏幕，非 `0` 虚拟屏）。

### 1. 多点触控原语
| 函数 | 参数 | 说明 |
| :--- | :--- | :--- |
| `TouchDown(x, y [, fingerID, displayId])` | `int, int, int, int` | 按下指定指针，自动处理单指 `ACTION_DOWN` 与多指 `ACTION_POINTER_DOWN` |
| `TouchMove(x, y [, fingerID, displayId])` | `int, int, int, int` | 移动指定指针（自动携带同屏所有按下手指坐标） |
| `TouchUp(x, y [, fingerID, displayId])` | `int, int, int, int` | 抬起指定指针，自动处理多指 `ACTION_POINTER_UP` 与末指 `ACTION_UP` |
| `Reset([displayId])` | `int`（可选） | 释放指定屏幕或全部屏幕上残留的按下手指 |

**双指拖拽示例：**
```lua
TouchDown(200, 500, 0, 0)
TouchDown(520, 500, 1, 0)
sleep(50)
TouchMove(260, 500, 0, 0)
TouchMove(460, 500, 1, 0)
sleep(50)
TouchUp(260, 500, 0, 0)
TouchUp(460, 500, 1, 0)
```

### 2. 点击、长按与滑动
| 函数 | 参数 | 说明 |
| :--- | :--- | :--- |
| `Click(x, y [, fingerID, displayId])` | `int, int, int, int` | 单击（默认按压 50ms 后安全抬起） |
| `LongClick(x, y [, duration, fingerID, displayId])` | `duration` 默认 `1000` (ms) | 长按指定时长 |
| `Swipe(x1, y1, x2, y2 [, duration, fingerID, displayId])` | `duration` 默认 `500` (ms) | 直线平滑插值滑动 |
| `Swipe2(x1, y1, x2, y2 [, duration, fingerID, displayId])` | `duration` 默认 `500` (ms) | **三阶贝塞尔曲线自然滑动**（自适应弧度 + 加减速缓动 + 微抖动） |

### 3. 系统按键与全局动作
| 函数 | 参数 | 说明 |
| :--- | :--- | :--- |
| `Home([displayId])` | `int` | 按下 Home 键 |
| `Back([displayId])` | `int` | 按下返回键 |
| `Recents([displayId])` | `int` | 显示最近任务 |
| `VolumeUp([displayId])` | `int` | 音量加 |
| `VolumeDown([displayId])` | `int` | 音量减 |
| `Camera()` | 无 | 模拟按下照相键 |
| `KeyAction(code [, displayId])` | `int, int` | 单击指定 `KEYCODE_*` 按键 |
| `KeyActionDown(code [, displayId])` | `int, int` | 按下指定按键 |
| `KeyActionUp(code [, displayId])` | `int, int` | 弹起指定按键 |
| `Notifications()` | 无 | 拉出通知栏 |
| `QuickSettings()` | 无 | 展开快速设置（下拉通知栏到底） |
| `CollapsePanels()` | 无 | 收起通知栏/快捷面板 |
| `PowerDialog()` | 无 | 弹出系统电源键菜单 |

**内置全局 `KEYCODE_*` 常量：**
`KEYCODE_HOME (3)`、`KEYCODE_BACK (4)`、`KEYCODE_CALL (5)`、`KEYCODE_ENDCALL (6)`、`KEYCODE_DPAD_UP (19)`、`KEYCODE_DPAD_DOWN (20)`、`KEYCODE_DPAD_LEFT (21)`、`KEYCODE_DPAD_RIGHT (22)`、`KEYCODE_DPAD_CENTER (23)`、`KEYCODE_VOLUME_UP (24)`、`KEYCODE_VOLUME_DOWN (25)`、`KEYCODE_POWER (26)`、`KEYCODE_CAMERA (27)`、`KEYCODE_TAB (61)`、`KEYCODE_SPACE (62)`、`KEYCODE_ENTER (66)`、`KEYCODE_DEL (67)`、`KEYCODE_MENU (82)`、`KEYCODE_SEARCH (84)`、`KEYCODE_ESCAPE (111)`、`KEYCODE_APP_SWITCH (187)`。

### 4. 其他全局工具函数
* `sleep(ms)`：当前线程休眠指定毫秒。
* `DexPid()`：返回当前托管运行的后端 Java DEX 进程 PID。

### 5. 独立 `uinput` 与 `uhid` 硬件级触控函数（`libautoplay_touch.so`）
`dist/<abi>/libautoplay_touch.so` 是纯静态零依赖的独立原生共享库（约 168–281 KB），推送到 `/data/local/tmp/libautoplay_touch.so` 后，**无需任何模式切换**，直接在 Lua 里按后缀调用独立函数（**大驼峰与小驼峰双别名均支持**，首次调用自动懒加载并支持 `uinput` / `uhid` / `InputManager` 三套同脚本共存零冲突）：

#### `uinput` 函数族（Linux `/dev/uinput` MT Protocol Type B）
| 函数（大小写首字母均可） | 参数 | 说明 |
| :--- | :--- | :--- |
| `Click_uinput` / `click_uinput` | `(x, y [, fingerID])` | 高拟真单击（正态按压时长 + 亚像素微颤 + 动态压力/面积） |
| `LongClick_uinput` / `longClick_uinput` | `(x, y [, duration, fingerID])` | 高拟真长按（呼吸微抖） |
| `Swipe_uinput` / `swipe_uinput` | `(x1, y1, x2, y2 [, duration, fingerID])` | 平滑加减速直线滑动 |
| `Swipe2_uinput` / `swipe2_uinput` | `(x1, y1, x2, y2 [, duration, fingerID])` | Minimum-Jerk 三阶贝塞尔自然滑动 |
| `TouchDown_uinput` / `touchDown_uinput` | `(x, y [, fingerID])` | 多指按下（`fingerID: 0~9`） |
| `TouchMove_uinput` / `touchMove_uinput` | `(x, y [, fingerID])` | 多指移动 |
| `TouchUp_uinput` / `touchUp_uinput` | `(x, y [, fingerID])` | 多指抬起 |
| `Release_uinput` / `release_uinput` | `()` | 提前注销并销毁 uinput 虚拟设备（退出时自动调用） |

#### `uhid` 函数族（Linux `/dev/uhid` Digitizer 硬件驱动）
| 函数（大小写首字母均可） | 参数 | 说明 |
| :--- | :--- | :--- |
| `Click_uhid` / `click_uhid` | `(x, y [, fingerID])` | UHID 高拟真单击 |
| `LongClick_uhid` / `longClick_uhid` | `(x, y [, duration, fingerID])` | UHID 高拟真长按 |
| `Swipe_uhid` / `swipe_uhid` | `(x1, y1, x2, y2 [, duration, fingerID])` | UHID 平滑直线滑动 |
| `Swipe2_uhid` / `swipe2_uhid` | `(x1, y1, x2, y2 [, duration, fingerID])` | UHID 三阶贝塞尔自然滑动 |
| `TouchDown_uhid` / `touchDown_uhid` | `(x, y [, fingerID])` | UHID 按下 |
| `TouchMove_uhid` / `touchMove_uhid` | `(x, y [, fingerID])` | UHID 移动 |
| `TouchUp_uhid` / `touchUp_uhid` | `(x, y [, fingerID])` | UHID 抬起 |
| `Release_uhid` / `release_uhid` | `()` | 提前注销并销毁 uhid 虚拟设备（退出时自动调用） |

#### 辅助配置与同脚本混用示例
```lua
-- 可选：自定义 .so 路径（默认即为 /data/local/tmp/libautoplay_touch.so）
-- SetTouchSoPath("/data/local/tmp/libautoplay_touch.so")
-- 可选：横竖屏切换时动态同步分辨率和旋转角 (0 / 90 / 180 / 270)
-- SetTouchDisplay(1280, 720, 90)

-- 三套方式可直接混用，互不干扰
Click(360, 640, 0, 0)                      -- 走 InputManager (支持虚拟屏 displayId)
click_uinput(360, 640, 0)                  -- 走 /dev/uinput 硬件级多指触屏
click_uhid(360, 640, 0)                    -- 走 /dev/uhid 硬件级 Digitizer
Swipe2_uinput(360, 950, 360, 350, 320, 0)  -- uinput 贝塞尔滑动
Swipe2_uhid(360, 950, 360, 350, 320, 0)    -- uhid 贝塞尔滑动
```

#### 也可通过 LuaJIT FFI 直接加载 `/data/local/tmp/libautoplay_touch.so` 调用 C ABI
```lua
local ffi = require("ffi")
ffi.cdef[[
    int  ap_touch_click_ex(int backend, int x, int y, int finger_id);
    int  ap_touch_swipe_bezier_ex(int backend, int x1, int y1, int x2, int y2, int duration_ms, int finger_id);
    void ap_touch_destroy_backend(int backend);
    const char* ap_touch_last_error(void);
]]

local touch = ffi.load("/data/local/tmp/libautoplay_touch.so")
-- backend: 1=UINPUT, 2=UHID (首次调用自动初始化，无需手动 init)
touch.ap_touch_click_ex(1, 360, 640, 0)
touch.ap_touch_click_ex(2, 360, 640, 0)
touch.ap_touch_destroy_backend(0)
```

---

## 三、`uiacc` 节点操作 API（免开启 App 无障碍）

### 1. 创建与释放
* `local acc = uiacc.New([displayId])`：创建选择器实例。`displayId = 0` 为主屏幕，虚拟屏节点查询需 Android 11+。
* `uiacc.Release()` / `acc:Release()`：断开无障碍连接并释放节点缓存。

> **注意**：Lua 中对象方法请使用**冒号 `:`** 调用（如 `acc:Text("确定"):FindOnce()`）。每次执行 `FindOnce()`、`Find()`、`WaitFor()` 或 `Click()` 后，`acc` 上已设置的筛选条件会自动清空，可直接复用同一个 `acc` 进行下一次查询。

### 2. `Rect` 矩形结构体字段
`GetBounds()` 与 `GetBoundsInParent()` 返回的 table 包含以下字段：

| 字段名 | 类型 | 说明 |
| :--- | :--- | :--- |
| `Left` / `Right` / `Top` / `Bottom` | `int` | 矩形左、右、上、下边界坐标 |
| `CenterX` / `CenterY` | `int` | 矩形中心点 X、Y 坐标 |
| `Width` / `Height` | `int` | 矩形宽度与高度 |

### 3. `Uiacc` 选择器筛选条件（支持任意链式组合）

#### 字符串匹配（5 组 × 5 种 = 25 个方法）
每组均提供精确匹配、包含、前缀、后缀、正则（Java `Pattern` 语法）5 个方法：
* **文本**：`acc:Text(v)`、`TextContains(v)`、`TextStartsWith(v)`、`TextEndsWith(v)`、`TextMatches(regex)`
* **描述**：`acc:Desc(v)`、`DescContains(v)`、`DescStartsWith(v)`、`DescEndsWith(v)`、`DescMatches(regex)`
* **控件 ID**：`acc:Id(v)`、`IdContains(v)`、`IdStartsWith(v)`、`IdEndsWith(v)`、`IdMatches(regex)`
* **类名**：`acc:ClassName(v)`、`ClassNameContains(v)`、`ClassNameStartsWith(v)`、`ClassNameEndsWith(v)`、`ClassNameMatches(regex)`
* **包名**：`acc:PackageName(v)`、`PackageNameContains(v)`、`PackageNameStartsWith(v)`、`PackageNameEndsWith(v)`、`PackageNameMatches(regex)`

#### 区域与序号匹配（5 个方法）
* `acc:Bounds(left, top, right, bottom)`：边界完全相等
* `acc:BoundsInside(left, top, right, bottom)`：控件完全位于指定矩形区域内
* `acc:BoundsContains(left, top, right, bottom)`：控件完全包含指定矩形区域
* `acc:DrawingOrder(order)`：控件在父容器中的绘制顺序
* `acc:Index(idx)`：控件在父容器中的子索引（0-based）

#### 布尔状态匹配（15 个方法）
`acc:Clickable(bool)`、`LongClickable(bool)`、`Checkable(bool)`、`Selected(bool)`、`Enabled(bool)`、`Scrollable(bool)`、`Editable(bool)`、`MultiLine(bool)`、`Checked(bool)`、`Focusable(bool)`、`Dismissable(bool)`、`Focused(bool)`、`ContextClickable(bool)`、`Visible(bool)`、`Password(bool)`

#### 执行查询与快捷操作（4 个方法）
* `acc:FindOnce()` → 返回匹配的第一个 `UiObject`，未找到返回 `nil`。
* `acc:Find()` → 返回所有匹配节点组成的 Lua 数组 `{ obj1, obj2, ... }`（1-based，可用 `ipairs` 遍历；未找到返回空表 `{}`）。
* `acc:WaitFor([timeoutMs])` → 轮询等待控件出现，找到立即返回 `UiObject`；`timeoutMs == 0` 或省略表示无限等待，超时返回 `nil`。
* `acc:Click(text)` → 查找屏幕上的目标文本并点击（可点击控件优先无障碍点击，否则点击中心坐标），返回 `boolean`。

### 4. `UiObject` 节点对象方法大全

#### 交互操作（16 个，均返回 `boolean`）
| 方法 | 说明 |
| :--- | :--- |
| `obj:Click()` | 对控件执行无障碍点击（`ACTION_CLICK`） |
| `obj:ClickCenter()` | 通过 `InputManager` 点击控件中心坐标（不受 `clickable=false` 限制） |
| `obj:ClickLongClick()` | 对控件执行无障碍长按（`ACTION_LONG_CLICK`） |
| `obj:SetText(str)` | 设置输入框文本内容（`ACTION_SET_TEXT`） |
| `obj:SetSelection(start, end)` | 设置输入框选中文字范围 |
| `obj:Copy()` / `Cut()` / `Paste()` | 复制 / 剪切 / 粘贴 |
| `obj:ScrollForward()` / `ScrollBackward()` | 向前 / 向后滚动列表容器 |
| `obj:Expand()` / `Collapse()` | 展开 / 折叠控件 |
| `obj:Show()` | 触发控件显示到屏幕内（`ACTION_SHOW_ON_SCREEN`） |
| `obj:Select()` / `ClearSelect()` | 选中 / 清除选中状态 |
| `obj:SetVisibleToUser(isVisible)` | 设置节点可见标记 |

#### 属性读取（26 个，本地快照零延迟读取）
* **字符串（5 个）**：`GetId()`、`GetText()`、`GetDesc()`、`GetPackageName()`、`GetClassName()`
* **矩形（2 个）**：`GetBounds()`、`GetBoundsInParent()`
* **数值（3 个）**：`GetChildCount()`、`GetDrawingOrder()`、`GetIndex()`
* **布尔（16 个）**：`GetClickable()`、`GetLongClickable()`、`GetCheckable()`、`GetSelected()`、`GetEnabled()`、`GetScrollable()`、`GetEditable()`、`GetMultiLine()`、`GetChecked()`、`GetFocused()`、`GetFocusable()`、`GetDismissable()`、`GetContextClickable()`、`GetVisible()`、`GetPassword()`、`GetAccessibilityFocused()`

#### 层级遍历与格式化（4 个）
* `obj:GetParent()` → 返回父节点 `UiObject` 或 `nil`
* `obj:GetChild(index)` → 返回第 `index` 个子节点（**0-based**，如 `obj:GetChild(0)` 为第一个子节点）或 `nil`
* `obj:GetChildren()` → 返回所有子节点数组（1-based，可用 `for i, child in ipairs(obj:GetChildren())` 遍历）
* `obj:ToString()` → 返回可读节点摘要文本（已绑定 `__tostring`，可直接 `print(obj)`）

---

## 四、`app` 应用管理与 Intent 交互 API（支持免 `app.` 前缀直接调用）

> 所有接口均已同步暴露到全局 `_G`（如直接写 `Launch("com.tencent.mm", 0)`、`CurrentPackage()`），同时完全兼容 `app.*` 命名空间写法。
> 唯一与 `files` 同名的全局 `GetName(arg)` 会智能分发：含 `/` 或 `\` 时按文件路径取文件名，否则优先查应用名称；如需显式指定，可使用 `GetAppName(pkg)` 或 `app.GetName(pkg)`。

### 1. 应用信息与页面状态
| 方法 | 返回值 | 说明 |
| :--- | :--- | :--- |
| `app.CurrentPackage()` | `string` | 获取当前前台应用包名 |
| `app.CurrentActivity()` | `string` | 获取当前前台 Activity 完整类名 |
| `app.SelfPackage()` | `string` | 获取当前宿主自身包名（独立壳子默认 `com.android.shell`，可用环境变量 `AUTOPLAY_SELF_PACKAGE` 覆盖） |
| `app.GetList([includeSystemApps])` | `table` | 获取已安装应用包名列表（`true` 含系统应用，`false` 仅第三方应用） |
| `app.GetName(packageName)` | `string` | 获取应用名称（如 `"设置"`） |
| `app.GetIcon(packageName)` | `string` | 获取应用图标原始 PNG 二进制字节串，可直接写入 `.png` 文件 |
| `app.GetVersion(packageName)` | `string` | 获取应用版本号 |
| `app.IsInstalled(packageName)` | `bool` | 判断是否已安装指定应用 |
| `app.GetBrowserPackage()` | `string` | 获取系统默认浏览器包名 |

### 2. 启动、安装、卸载与管理
| 方法 | 参数 | 说明 |
| :--- | :--- | :--- |
| `app.Launch(pkg [, displayId])` | `string, int` | 启动应用；支持 `"包名"` 或 `"包名/类名"` 格式及指定虚拟屏 `displayId` |
| `app.OpenSetting(packageName)` | `string` | 打开应用详情设置页 |
| `app.OpenUrl(url)` | `string` | 用默认浏览器打开指定网址 |
| `app.ViewFile(path)` / `app.EditFile(path)` | `string` | 调用其他应用查看 / 编辑文件（自动推断 MIME 并编码中文/空格路径） |
| `app.Install(path)` | `string` | 静默安装 `.apk` 与 `.xapk`（流式管道写入，支持多 Split APK 会话与 OBB 释放） |
| `app.Uninstall(packageName)` | `string` | 卸载应用 |
| `app.Clear(packageName)` | `string` | 清除应用数据 |
| `app.ForceStop(packageName)` | `string` | 强制停止应用 |
| `app.Disable(packageName)` / `app.Enable(packageName)` | `string` | 禁用 / 启用应用 |
| `app.EnableAccessibility(pkg)` / `app.DisableAccessibility(pkg)` | `string` | 启用 / 关闭指定应用（或 `包名/服务类`）的无障碍服务，不影响其他已启用服务 |
| `app.IgnoreBattOpt(packageName)` | `string` | 将应用加入电池优化白名单 |

### 3. 进阶 Intent 交互（`IntentOptions`）
`app.StartActivity(options)`、`app.SendBroadcast(options)`、`app.StartService(options)` 均接收一个表（支持 `app.IntentOptions{ ... }` 或直接传 Lua `{ ... }`）：

| 字段 | 类型 | 说明 |
| :--- | :--- | :--- |
| `Action` | `string` | 动作名（如 `"android.intent.action.VIEW"`；支持简写 `"VIEW"`/`"SEND"` 自动补全前缀） |
| `Type` | `string` | MIME 类型（如 `"text/plain"`、`"image/*"`） |
| `Data` | `string` | 数据 URI（如 `"https://example.com"`、`"file:///sdcard/1.txt"`） |
| `Category` | `table` | 类别字符串数组（支持简写自动补全 `android.intent.category.`） |
| `PackageName` | `string` | 目标包名，也支持 `"包名/类名"` 直接指定组件 |
| `ClassName` | `string` | 可选，配合 `PackageName` 指定精确组件类名 |
| `Extras` | `table` | 键值对参数，自动按 `string`/`number`/`boolean` 映射为 `--es`/`--ei`/`--ef`/`--ez` |
| `Flags` | `table` | 标志数组（如 `{"FLAG_ACTIVITY_NEW_TASK", "FLAG_ACTIVITY_CLEAR_TOP"}`） |
| `DisplayId` | `int` | 可选（仅 `StartActivity`），启动到指定虚拟屏 |

**使用示例：**
```lua
app.Launch("com.android.settings", 0)
sleep(600)
print("当前应用:", app.CurrentPackage(), app.CurrentActivity())

-- 保存应用图标为 PNG
local png = app.GetIcon("com.android.settings")
if #png > 0 then
    local f = io.open("/sdcard/settings_icon.png", "wb")
    f:write(png)
    f:close()
end

-- 通过 IntentOptions 打开 Wi-Fi 设置页
app.StartActivity(app.IntentOptions{
    Action = "android.settings.WIFI_SETTINGS",
    Flags = { "FLAG_ACTIVITY_NEW_TASK" },
})

-- 发送广播
app.SendBroadcast({
    Action = "com.example.MY_EVENT",
    Extras = { msg = "done", code = 0, ok = true }
})
```

---

## 五、`device` 设备信息与系统控制 API（支持免 `device.` 前缀直接调用）

> 所有静态设备属性与控制接口均已暴露到全局 `_G`（如直接写 `Model`、`SdkInt`、`GetDisplayInfo(0)`、`SetDisplayPower(false)`），同时兼容 `device.*` 写法。

### 1. 静态设备信息属性（启动时一次性加载，零延迟读取）
`device.CpuAbi`、`device.BuildId`、`device.Broad`（兼容 `device.Board`）、`device.Brand`、`device.Device`、`device.Model`、`device.Product`、`device.Bootloader`、`device.Hardware`、`device.Fingerprint`、`device.Serial`、`device.SdkInt`（`int`）、`device.Incremental`、`device.Release`、`device.BaseOS`、`device.SecurityPatch`、`device.Codename`。

### 2. 屏幕、网络、标识与通知
| 方法 | 返回值 | 说明 |
| :--- | :--- | :--- |
| `device.GetDisplayInfo([displayId=0])` | `w, h, dpi, rotation` | 返回指定屏幕宽、高、DPI 与旋转角度（`0/90/180/270`） |
| `device.GetImei()` | `string` | 获取设备 IMEI（无基带/权限受限时返回空串） |
| `device.GetAndroidId()` | `string` | 获取设备 Android ID |
| `device.GetWifiMac()` | `string` | 获取 Wi-Fi 网卡 MAC 地址 |
| `device.GetWlanMac()` | `string` | 获取以太网网卡 MAC 地址（无以太网时回退 `wlan0`） |
| `device.GetIp()` | `string` | 获取设备局域网 IPv4 地址 |
| `device.GetNotification()` | `table` | 获取当前所有通知数组，每项含 `Id` / `PackageName` / `Title` / `Text` / `Tag` |

### 3. 亮度、音量、电池、内存与电源控制
| 分类 | 方法 | 说明 |
| :--- | :--- | :--- |
| **亮度** | `device.GetBrightness()` / `GetBrightnessMode()` | 屏幕亮度（`0~255`）与调节模式（`0` 手动 / `1` 自动） |
| **音量** | `GetMusicVolume()` / `GetNotificationVolume()` / `GetAlarmVolume()` | 读取媒体 / 通知 / 闹钟音量 |
| | `GetMusicMaxVolume()` / `GetNotificationMaxVolume()` / `GetAlarmMaxVolume()` | 读取对应最大音量 |
| | `SetMusicVolume(v)` / `SetNotificationVolume(v)` / `SetAlarmVolume(v)` | 设置媒体 / 通知 / 闹钟音量 |
| **电池** | `device.GetBattery()` / `GetBatteryStatus()` | 读取电量（`0~100`）与状态（`1` 未充电 / `2` 充电中 / `3` 未插电 / `4` 不充电 / `5` 已充满） |
| | `SetBatteryLevel(v)` / `SetBatteryStatus(v)` / `ResetBattery()` | 模拟设置电量/状态，或还原真实电池状态 |
| **内存** | `device.GetTotalMem()` / `GetAvailMem()` | 设备总内存 / 当前可用内存（单位 `KB`） |
| **屏幕电源** | `device.IsScreenOn()` / `IsScreenUnlock()` | 判断屏幕是否点亮 / 是否已解锁 |
| | `device.SetDisplayPower(on)` | **熄屏挂机**（`false` 关闭物理屏幕背光但不锁屏、不影响脚本继续运行；`true` 恢复亮屏） |
| | `device.WakeUp()` / `KeepScreenOn()` / `Reboot()` | 唤醒屏幕与 CPU / 保持常亮 / 重启设备 |
| **震动** | `device.Vibrate(ms)` / `CancelVibration()` | 震动指定毫秒 / 取消当前震动 |

**使用示例：**
```lua
local w, h, dpi, rot = device.GetDisplayInfo(0)
print(string.format("%s (Android %s / API %d) %dx%d@%d rot=%d IP=%s",
    device.Model, device.Release, device.SdkInt, w, h, dpi, rot, device.GetIp()))

-- 熄屏挂机 2 秒后恢复亮屏
device.SetDisplayPower(false)
sleep(2000)
device.SetDisplayPower(true)

-- 读取当前通知栏消息
for _, n in ipairs(device.GetNotification()) do
    print(n.Id, n.PackageName, n.Title, n.Text, n.Tag)
end
```

---

## 六、`files` 原生文件操作 API（`libautoplay_files.so`，零 Java 依赖，免前缀调用）

`files` 模块由纯 Native C++ 编译为独立动态库 **`libautoplay_files.so`**（静态链接 `c++_static`，仅依赖系统 `libc/libdl/libm`），默认从 `/data/local/tmp/libautoplay_files.so` 动态加载，**无需经过 Java DEX**，零 IPC 开销。

* 所有 22 个接口均可**直接免前缀调用**（如 `Write("/sdcard/a.txt", "hi")`、`GetMd5(...)`），也兼容 `files.*` 写法。
* `GetName(arg)` 全局智能分发（路径走 `files.GetName`，包名走 `app.GetName`），亦提供显式全局别名 `GetFileName(path)` 与 `GetAppName(pkg)`。
* 可用 `SetFilesSoPath(path)` 自定义 `.so` 路径（默认 `/data/local/tmp/libautoplay_files.so`）。

### 1. 路径判断与目录创建
| 方法 | 返回值 | 说明 |
| :--- | :--- | :--- |
| `IsFile(path)` | `bool` | 判断路径是否为普通文件 |
| `IsDir(path)` | `bool` | 判断路径是否为文件夹 |
| `IsEmptyDir(path)` | `bool` | 判断文件夹是否为空（非文件夹返回 `false`） |
| `Exists(path)` | `bool` | 判断文件或文件夹是否存在 |
| `Create(path)` | `bool` | 创建文件或文件夹（以 `/` 结尾建目录，已存在返回 `true`，自动建父目录） |
| `EnsureDir(path)` | `bool` | 递归确保目录存在 |

### 2. 文本与二进制读写
| 方法 | 返回值 | 说明 |
| :--- | :--- | :--- |
| `Read(path)` | `string` | 读取文本文件全部内容（失败返回空串） |
| `ReadBytes(path)` | `string` | 二进制安全读取原始字节（Lua 字符串可完整保存 `\0` 等任意字节） |
| `Write(path, text)` | `bool` | 写入文本，不存在则自动创建父目录与文件，存在则覆盖 |
| `WriteBytes(path, bytes)` | `bool` | 写入字节数据；`bytes` 支持 **Lua 原始字节串** 或 **1-based 字节数组表 `{0x00, 0xFF}`** |
| `Append(path, text)` | `bool` | 向文件末尾追加文本（不存在则创建） |
| `AppendBytes(path, bytes)` | `bool` | 向文件末尾追加字节数据（同样支持字节串或字节数组表） |

### 3. 复制、移动、重命名、删除与遍历
| 方法 | 返回值 | 说明 |
| :--- | :--- | :--- |
| `Copy(fromPath, toPath)` | `bool` | 复制文件或**递归复制目录**（自动创建目标父目录） |
| `Move(fromPath, toPath)` | `bool` | 移动文件或目录；优先原子 `rename`，跨分区（如 `/sdcard` ↔ `/data/local/tmp`）遇到 `EXDEV` 自动回退为复制+删除 |
| `Rename(path, newName)` | `bool` | 在同目录下重命名文件或目录 |
| `Remove(path)` | `bool` | 删除文件或**递归删除整个文件夹**（符号链接不跟随解引用） |
| `ListDir(path)` | `table` | 列出目录下所有条目名称（不含 `.` 和 `..`，按字典序排序） |

### 4. 路径解析与哈希
| 方法 | 返回值 | 说明 |
| :--- | :--- | :--- |
| `GetName(path)` / `GetFileName(path)` | `string` | 获取文件名（如 `"/sdcard/example.txt"` → `"example.txt"`） |
| `GetNameWithoutExtension(path)` | `string` | 获取不含扩展名的文件名（隐藏文件如 `".gitignore"` 完整保留） |
| `GetExtension(path)` | `string` | 获取扩展名，不含点号（如 `"txt"`；无扩展名或隐藏文件返回 `""`） |
| `GetMd5(path)` | `string` | 流式计算文件 32 位小写 MD5（纯 C++ RFC 1321，大文件低内存） |
| `Path(relativePath)` | `string` | 相对路径转绝对路径（已存在走 `realpath`，不存在走词法归一化处理 `.` / `..`） |

**使用示例（免前缀 & FFI 直连）：**
```lua
EnsureDir("/sdcard/demo")
Write("/sdcard/demo/a.txt", "Hello, World!")
Append("/sdcard/demo/a.txt", "\nAutoPlay")
print(Read("/sdcard/demo/a.txt"))
print("MD5:", GetMd5("/sdcard/demo/a.txt"))

-- 写入应用图标 PNG（免 app. / files. 前缀）
local png = GetIcon("com.android.settings")
WriteBytes("/sdcard/demo/settings.png", png)

-- 跨分区移动到 /data/local/tmp
Move("/sdcard/demo/a.txt", "/data/local/tmp/a.txt")
print("文件列表:", table.concat(ListDir("/sdcard/demo"), ", "))
Remove("/sdcard/demo")

-- 也可通过 LuaJIT FFI 直接调用 libautoplay_files.so 导出的 C ABI
local ffi = require("ffi")
ffi.cdef[[
    int   ap_files_exists(const char* path);
    char* ap_files_get_md5(const char* path);
    void  ap_files_free(void* ptr);
]]
local flib = ffi.load("/data/local/tmp/libautoplay_files.so")
local ptr = flib.ap_files_get_md5("/data/local/tmp/a.txt")
print("FFI MD5:", ffi.string(ptr))
flib.ap_files_free(ptr)
```

---

## 七、实战脚本范例

### 范例 1：等待页面加载、输入文本并点击按钮
```lua
local acc = uiacc.New(0)

-- 等待搜索框出现（最多 5 秒）
local input = acc:Editable(true):Visible(true):WaitFor(5000)
if input then
    input:ClickCenter()
    sleep(200)
    input:SetText("Wi-Fi")
    sleep(200)
    KeyAction(KEYCODE_ENTER, 0)
end

-- 查找结果列表并打印前 5 项
sleep(800)
local items = acc:ClassNameEndsWith("TextView"):TextMatches(".+"):Visible(true):Find()
for i = 1, math.min(5, #items) do
    local r = items[i]:GetBounds()
    print(i, items[i]:GetText(), r.CenterX, r.CenterY)
end

uiacc.Release()
```

### 范例 2：滚动查找目标条目并点击
```lua
local acc = uiacc.New(0)

for attempt = 1, 5 do
    local target = acc:TextContains("关于手机"):Visible(true):FindOnce()
    if target then
        target:ClickCenter()
        print("已点击关于手机")
        break
    end
    local list = acc:Scrollable(true):Visible(true):FindOnce()
    if not list or not list:ScrollForward() then
        Swipe2(360, 1000, 360, 350, 350, 0, 0)
    end
    sleep(400)
end

uiacc.Release()
```

### 范例 3：利用 LuaJIT FFI 拓展原生 C/SO 能力
```lua
local ffi = require("ffi")

ffi.cdef[[
    int getpid(void);
    int usleep(unsigned int usec);
    int autoplay_native_add(int a, int b);
]]

print("当前外壳 PID:", ffi.C.getpid())
print("调用 C++ 宿主导出的函数:", ffi.C.autoplay_native_add(10, 20))
-- 也可以 ffi.load("/data/local/tmp/libmyalgo.so") 加载你自己的 C/C++ 视觉算法库
```

---

## 八、虚拟屏幕模块（`vdisplay` — Android 10+）

`vdisplay` 模块用于创建独立的系统级 `VirtualDisplay`（带 `PUBLIC / OWN_CONTENT_ONLY / SUPPORTS_TOUCH / TRUSTED` 标志），实现多应用并行、全分辨率后台运行，并原生集成 **Android 悬浮预览窗口**（右上角支持 **最小化 `−` / 最大化 `□` / 关闭 `×`**、标题栏自由拖动、右下角手柄 `◢` 等比放大缩小）。

> * 所有模块均已统一使用命名空间前缀调用：`motion.*`、`vdisplay.*`、`uiacc.*`、`ui.*`、`app.*`、`device.*`、`files.*`（原 `app.Launch` 已移除，统一由 `v:LaunchApp` 启动）。
> * 亦可在电脑终端中执行 `scrcpy --display-id=<displayId>` 实时查看虚拟屏画面。

### 8.1 虚拟屏幕完整示例

```lua
-- 1. 创建 720x1280 @320dpi 虚拟屏幕
local v, err = vdisplay.Create(720, 1280, 320)
assert(v, "创建虚拟屏失败: " .. tostring(err))
local did = v:GetDisplayId()
print("虚拟屏幕 ID:", did)

-- 2. 在虚拟屏启动目标 App 并显示原生悬浮预览窗
v:LaunchApp("com.example.app")
v:SetTitle("应用预览 · 虚拟屏 #" .. did)
v:ShowPreviewWindow(false) -- true 表示顺时针旋转 90°（适合横屏游戏）

-- 默认未设置 SetTouchCallback 时，用户在预览窗点击/滑动哪个位置，即直接透传点击虚拟屏内对应位置！
-- 若需拦截自定义触摸逻辑：
-- v:SetTouchCallback(function(x, y, action, displayId)
--     print(x, y, action, displayId)
-- end)
-- 传 nil 恢复默认直接点击虚拟屏：
-- v:SetTouchCallback(nil)

-- 3. 之前的 motion / uiacc / device 均已完整支持虚拟屏 displayId
local w, h, dpi, rot = device.GetDisplayInfo(did)
motion.Swipe2(w / 2, h * 0.75, w / 2, h * 0.25, 320, 0, did)
local node = uiacc.New(did):Visible(true):FindOnce()
if node then node:ClickCenter() end

ui.Sleep(5000)
v:HidePreviewWindow()
v:Destroy()
```

### 8.2 `vdisplay` API 速查

| 函数 | 说明 |
|---|---|
| `vdisplay.Create(width, height, dpi)` | 创建虚拟屏幕，返回 `Vdisplay` 对象（失败返回 `nil, err`） |
| `v:GetDisplayId()` | 获取虚拟屏幕 `displayId`（`> 0`） |
| `v:LaunchApp(packageName)` | 在该虚拟屏中启动应用（支持包名或 `"包名/类名"`） |
| `v:SetTitle(title)` | 设置虚拟屏原生预览窗标题 |
| `v:ShowPreviewWindow(rotated)` | 展示原生悬浮预览窗（右上角最小化/最大化/关闭，标题栏拖动，右下角缩放） |
| `v:HidePreviewWindow()` | 隐藏预览窗（虚拟屏继续在后台运行） |
| `v:SetTouchCallback(fn \| nil)` | 自定义预览窗触摸回调 `fn(x, y, action, displayId)`；不设置或传 `nil` 默认直接点击虚拟屏内 App |
| `v:Destroy()` | 销毁虚拟屏幕并关闭预览窗、释放所有资源 |

---

## 九、原生悬浮 UI 模块（`ui` — 扁平函数式，无嵌套表）

`ui` 模块采用 **懒人精灵风格的扁平函数 + 参数写法**，彻底告别难以阅读的嵌套 Lua 表！底层由内置 DEX 的 `FlatUiManager` + `WindowManager (TYPE_APPLICATION_OVERLAY = 2038)` 驱动，自动兼容 Android 7 ~ 16（Android 15+ 自动使用内嵌 `AutoPlayUIHost.apk` v9 透明代理，支持原生 `WebView` + JS 双向通信）。

> **关键特性**：
> * `ui.show(...)` 为非阻塞调用；当有悬浮窗显示时，全局 `sleep(ms)` 会自动切片轮询并实时派发 `onClick` / `onChange` / `onClose` / `onBackEvent` / `window.bridge.callLua` 回调；
> * 所有事件监听同时支持 **Lua 代码字符串**（如 `"onClick()"`）与 **函数闭包**（`function() ... end`）；
> * 内置 `jsonLib.encode` / `jsonLib.decode`，可直接配合 `TableView` 返回的 JSON 字符串解析。

### 9.1 快速示例（命令队列 + 控件 + 表格 + 配置存取）

```lua
function onClick()
    print("勾选状态:", ui.getValue("ckId1"))
    local all = ui.getData()
    print("账号输入:", all.editId1)
    ui.saveProfile("/sdcard/autoplay_ui.json")
    utils.Toast("配置已保存", -1, -1, 1500)
end

-- 使用 ui.beginUiQueue() / ui.endUiQueue() 一次性批量下发，秒建复杂界面
ui.beginUiQueue()
ui.newLayout("layout1", -1, -2)
ui.setTitleText("layout1", "AutoPlay 控制台")

ui.addTabView("layout1", "tab1")
ui.addTab("tab1", "lab1", "基础设置")
ui.addTab("tab1", "lab2", "数据表格")

ui.addTextView("lab1", "tv1", "账号：")
ui.addEditText("lab1", "editId1", "player01", 320, -2)
ui.setEditHintText("editId1", "请输入账号")

ui.newRow("lab1", "row1", -1, -2, "gid_opt")
ui.addCheckBox("lab1", "ckId1", "自动挂机", true)
ui.addSpinner("lab1", "spin1", {"极速", "稳定", "省电"}, 0)

ui.newRow("lab1", "row2")
ui.addRadioGroup("lab1", "rg1", {"主线", "日常", "活动"}, 0, -2, -2, true)

ui.newRow("lab1", "row3")
ui.addButton("lab1", "btn1", "保存配置", 240, 60)
ui.setBackground("btn1", "#FF2F80ED")
ui.setOnClick("btn1", "onClick()")

-- 标签页 2：原生可交互表格
local headers = {"ID", "名称", "年龄"}
local data = { {"1", "李明", "25"}, {"2", "萧红", "30"} }
ui.addTableView("lab2", "tableview", headers, data, -1, 320)
ui.setOnChange("tableview", function()
    local idx = ui.getTableViewSelectIndex("tableview")
    if idx >= 0 then
        local row = jsonLib.decode(ui.getTableViewRowData("tableview", idx))
        utils.Toast("选中: " .. row[2], -1, -1, 1500)
    end
end)

ui.show("layout1", true)
ui.endUiQueue()

ui.loadProfile("/sdcard/autoplay_ui.json")
sleep(100000)
```

### 9.2 全部 `ui.*` 接口一览

| 分类 | 接口函数 |
|---|---|
| **布局与队列** | `ui.newLayout(name, [w], [h])`、`ui.newRow(layout, rowid, [w], [h], [gid])`、`ui.show(name, [isShowBottom], [x], [y], [isShowTitle])`、`ui.dismiss(name)`、`ui.beginUiQueue()`、`ui.endUiQueue()`、`ui.pollEvents(timeoutMs)`、`ui.closeAll()` |
| **创建控件** | `ui.addButton`、`ui.addTextView`、`ui.addEditText`、`ui.addCheckBox`、`ui.addRadioGroup`、`ui.addSpinner`、`ui.addImageView`、`ui.addLine`、`ui.addTabView`、`ui.addTab`、`ui.addWebView`、`ui.callJs` |
| **原生表格** | `ui.addTableView`、`ui.addTableViewRow`、`ui.removeTableViewRow`、`ui.getTableViewRowCnt`、`ui.getTableViewSelectIndex`、`ui.getTableViewRowData`、`ui.getTableViewAllData`、`ui.setTableViewAttrib` |
| **重设控件** | `ui.setButton`、`ui.setTextView`、`ui.setEditText`、`ui.setEditHintText`、`ui.setCheckBox`、`ui.setRadioGroup`、`ui.setSpinner`、`ui.setImageView`、`ui.setImageViewEx`、`ui.setLine`、`ui.setWebView` |
| **通用属性** | `ui.setText`、`ui.setTextColor`、`ui.setTextSize`、`ui.setAutoFitSize`、`ui.setBackground`、`ui.setTitleText`、`ui.setTitleBackground`、`ui.setEnable`、`ui.setFullScreen`、`ui.setGravity`、`ui.setInputType`、`ui.setPadding`、`ui.setVisiblity`（别名 `setVisibility`）、`ui.setRowVisibleByGid` |
| **读取与配置** | `ui.getText`、`ui.getTextColor`、`ui.getValue`、`ui.getData`、`ui.getEnable`（别名 `getEnabled`）、`ui.getVisible`、`ui.saveProfile`、`ui.loadProfile` |
| **事件绑定** | `ui.setOnClick`、`ui.setOnChange`、`ui.setOnClose`、`ui.setOnBackEvent` |

> **尺寸与可见性约定**：
> * `w, h` 单位为像素，`-1` 表示填满父容器，` -2` 表示自适应，省略默认自适应；
> * `ui.setVisiblity` / `ui.setRowVisibleByGid` 的 `state` 同时兼容懒人精灵（`0/1` 显示、`2` 隐藏占位、`3` 隐藏不占位）与 Android 原生值（`0` 显示、`4` INVISIBLE、`8` GONE）；
> * `ui.setGravity` 支持 `48` 上、`80` 下、`3` 左、`5` 右、`16` 垂直居中、`17` 居中；
> * `ui.setInputType` 支持 `1` 普通文本、`2` 数字、`3` 电话、`4` 日期时间、`128` 密码。

---

## 十、实时 H.264 多屏视频流与图像处理（`images` 模块）

`images` 模块采用 **Java 多屏硬件 H.264 实时推流 + Native C++17 `AMediaCodec` 三缓冲零拷贝解码 + 纯 C++ 无 OpenCV 图像与找图算法**（`libautoplay_images.so`）：

- **同时采集主屏 + 全部虚拟屏**：开启流后自动并行编码 `displayId = 0`（`DisplayManager.AutoMirror` / `SurfaceControl`）及所有活跃虚拟屏（`VDisplayFeeder` 复用单块 `Bitmap`，零 GC 抖动）。
- **零截图延迟、零拷贝指针传递**：`CaptureScreen`（实测 ~0.01ms）、`Clip`、`ToNrgba` 直接返回底层引用计数帧缓冲的 ROI 视图指针；`Pixel` / `FindColor` / `FindMultiColors` / `FindImage` 直接读取解码帧指针，不发生全屏像素拷贝。
- **Java 零内存泄漏设计**：有界丢帧队列隔离慢投屏客户端、`finally` 必释放 `MediaCodec` 输出缓冲、脚本退出或虚拟屏销毁时自动释放全部编码器、Surface 与 Socket。

### 10.1 实时流与远程投屏 API

```lua
-- 1. 启动主屏 (0) + 全部活跃虚拟屏实时 H.264 视频流（后续新建的虚拟屏也会自动开启）
images.StartStream(-1, 30, 4000000) -- displayId(-1 全部), fps, bitrate

-- 2. 启动 TCP 远程投屏服务端（输出标准 Annex-B H.264 码流）
-- 客户端可直接播放：ffplay -fflags nobuffer -flags low_delay -f h264 tcp://<设备IP>:18888
images.StartCastServer(18888, 0)    -- 投主屏
images.StartCastServer(18889, did)  -- 投指定虚拟屏

-- 3. 主动向远端客户端/服务端推送 H.264 视频流
images.PushStream("192.168.1.100", 19000, 0)

-- 4. 查询编解码统计状态 / 停止投屏与流
local info = images.GetStreamInfo(0)
print(info.width, info.height, info.framesDecoded)
images.StopCastServer(18888)
images.StopPushStream(0)
images.StopStream(-1)
```

### 10.2 新帧回调、零拷贝截屏与 FFI 直读

```lua
images.SetCallback(function(img, displayId)
    print("新帧:", displayId, img.width, img.height)
end)
ui.Sleep(1000) -- 或 images.PollCallback()
images.SetCallback(nil)

local full = images.CaptureScreen(0, 0, 0, 0, 0)      -- 零拷贝全屏视图
local roi  = images.Clip(full, 100, 200, 300, 400)    -- 零拷贝 ROI 指针偏移
local ffi  = require("ffi")
local ptr, w, h, stride = full:GetLightUserData()     -- 零拷贝直通 LuaJIT FFI
local px = ffi.cast("const uint8_t*", ptr)
```

### 10.3 颜色查找与多点比色 / 找色

```lua
local c = images.Pixel(100, 200, 0)
local ok = images.CmpColor(100, 200, "FFFFFF|CCCCCC-101010", 0.9, 0)
local x, y = images.FindColor(0, 0, 0, 0, "FFFFFF", 0.9, 0, 0)
local cnt = images.GetColorCountInRegion(0, 0, 0, 0, "FFFFFF", 0.9, 0)
local hit = images.DetectsMultiColors("369,1220,ffab2d-101010,370,1221,24b1ff-101010", 0.9, 0)
local mx, my = images.FindMultiColors(0, 0, 0, 0, "ffccff-151515,6,29,24b1ff-101010", 0.9, 0, 0)
local pts = images.FindMultiColorsAll(0, 0, 0, 0, "ffccff-151515,6,29,24b1ff-101010", 0.9, 0, 0)
```

### 10.4 图像编解码、滤波与无 OpenCV 模板匹配

```lua
-- 读写 & 编解码（纯 C++ / zlib PNG + Baseline JPEG + BMP + Base64）
local img = images.ReadFromPath("/sdcard/tpl.png")
local img2 = images.ReadFromBase64(b64)
local img3 = images.ReadFromBytes(files.ReadBytes("./res/btn.png"))
images.Save(img, "/sdcard/out.png", 100)
local b64 = images.EncodeToBase64(img, "png", 100)
local raw = images.EncodeToBytes(img, "jpg", 90)

-- 变换与滤波（MEAN_C 采用二维积分图 O(1)，GAUSSIAN_C 采用可分离高斯核）
local rsz = images.Resize(img, 360, 640)
local rot = images.Rotate(img, 90)
local gray = images.Grayscale(img)
local th = images.ApplyThreshold(img, 128, 255, "BINARY")
local ad = images.ApplyAdaptiveThreshold(img, 255, "MEAN_C", "BINARY", 11, 2)
local bin = images.ApplyBinarization(img, 128)

-- 纯 Native 模板找图（4x->2x->1x 金字塔 + 积分图均值剪枝 + 锚点早退 + NMS，720x1280 全屏找 80x80 约 34ms）
local tpl = files.ReadBytes("./res/start_btn.png")
local fx, fy = images.FindImage(0, 0, 0, 0, tpl, false, false, 0.85, 0)
local fx2, fy2 = images.FindImageFromImage(full, tpl, true, true, 0.85)
local allHits = images.FindImageAll(0, 0, 0, 0, tpl, false, false, 0.85, 0)
```

---

## 十一、系统与进程管理（`system` 模块）

`system` 模块底层封装于独立原生库 `libautoplay_sys.so`（与 `utils` 原生能力共用，零 Java 依赖，外壳按需 `dlopen` 加载），直接读取 Linux `/proc` 与 POSIX 系统调用：

| 函数 | 参数 | 返回值 | 说明 |
|---|---|---|---|
| `system.GetPid(processName)` | `string?`（空或省略表示自身） | `int` | 读取 `/proc/<pid>/cmdline`（含 `pidof`/`ps` 回退），未找到返回 `0` |
| `system.GetMemoryUsage(pid)` | `int?`（`0` 或省略表示自身） | `int` (KB) | 读取 `/proc/<pid>/status` `VmRSS`（含 `statm`/`ps`/`dumpsys` 回退） |
| `system.GetCpuUsage(pid)` | `int?`（`0` 或省略表示自身） | `number` (%) | 基于 `/proc/<pid>/stat` 与 `/proc/stat` 差值计算实时 CPU 占比（支持连续轮询零休眠与首次 100ms 瞬时采样） |
| `system.RestartSelf()` | 无 | 原地重启不返回 | 自动清理 DEX、虚拟屏、触控与图像资源后，按原参数 `execv` 原地重启当前脚本 |
| `system.SetBootStart(enable)` | `bool` | `bool, err?` | 需要 Root 权限，自动写入/移除 `/data/adb/service.d/autoplay_boot.sh`（兼容 Magisk / KernelSU / APatch 及 `init.d`），开机等待 `sys.boot_completed=1` 后后台拉起 |

```lua
local selfPid = system.GetPid("")
local uiPid   = system.GetPid("com.android.systemui")
print("selfPid=", selfPid, "mem(KB)=", system.GetMemoryUsage(0), "cpu(%)=", system.GetCpuUsage(0))
print("SystemUI pid=", uiPid, "mem(KB)=", system.GetMemoryUsage(uiPid))

-- Root 设备开启/关闭开机自启
local ok, err = system.SetBootStart(true)
print("SetBootStart:", ok, err)

-- 需要时安全原地重启自身（保留原命令行参数与 --script）
-- system.RestartSelf()
```

---

## 十二、工具函数（`utils` 模块）

`utils` 模块提供 Shell 执行、坐标化 Toast、原生模态提示/输入弹窗、真随机数及 Logcat/控制台双路日志：

| 函数 | 参数 | 返回值 | 说明 |
|---|---|---|---|
| `utils.Shell(cmd)` | `string` | `string` | 直接通过 `/system/bin/sh -c` 执行命令并返回 stdout+stderr |
| `utils.Toast(message, x, y, duration)` | `string, int, int, int` | `bool` | 显示原生暗色 Toast；`x/y` 传 `-1` 用默认底部居中，`duration` 传 `-1` 默认 `2000ms` |
| `utils.Alert(title, content, btn1Text, btn2Text)` | `string x4` | `int` | 原生模态弹窗，阻塞等待点击；`btn1Text=""` 自动隐藏按钮 1；点按钮 1 返回 `0`，按钮 2 返回 `1` |
| `utils.InputAlert(title, content, placeholder, defaultText, btn1Text, btn2Text)` | `string x6` | `string, bool` | 原生带输入框模态弹窗；点确认返回 `(输入文本, true)`，点取消返回 `("", false)` |
| `utils.Random(min, max)` | `int, int` | `int` | 读取 `/dev/urandom` 并用拒绝采样生成 `[min, max]` 闭区间无偏真随机整数 |
| `utils.LogI(label, ...)` | `string, ...` | 无 | 输出 INFO 日志到控制台 `stdout`（带毫秒时间戳）及 Android `logcat` |
| `utils.LogE(label, ...)` | `string, ...` | 无 | 输出 ERROR 日志到控制台 `stderr`（带毫秒时间戳）及 Android `logcat` |

```lua
local out = utils.Shell("ls -l /sdcard")
utils.Toast("Hello AutoPlay", -1, -1, -1)

local btn = utils.Alert("确认操作", "重置脚本数据？", "取消", "确认")
if btn == 1 then
    local note, ok = utils.InputAlert("输入", "请输入备注", "备注", "", "取消", "确定")
    if ok then utils.LogI("Config", "备注:", note) end
end

local r = utils.Random(1, 10)
utils.LogI("Random", "生成真随机数:", r)
utils.LogE("Demo", "示例错误日志")
```

---

## 十三、网络请求（`https` 模块，独立 `libautoplay_https.so` + 系统 BoringSSL）

`https` 模块封装于独立原生库 `libautoplay_https.so`（外壳按需 `dlopen` 加载，零 Java 依赖），运行时动态加载 Android 系统 `libssl.so` 与系统 CA 证书库（`/apex/com.android.conscrypt/cacerts` 与 `/system/etc/security/cacerts`），完整支持 TLS 1.2/1.3、SNI、非阻塞超时控制、自动重定向（301/302/303/307/308）、`Transfer-Encoding: chunked` 与 `gzip`/`deflate` 自动解压：

| 函数 | 参数 | 返回值 | 说明 |
|---|---|---|---|
| `https.Get(url, timeout)` | `string, int` | `code, data` | 发送 HTTP/HTTPS GET 请求；`timeout` 为毫秒（`0` 不限时）；网络异常返回 `0, errMsg` |
| `https.Post(url, data, headers, timeout)` | `string, bytes, table?, int` | `code, data` | 发送 POST 请求；`headers` 为 `nil` 或未指定 `Content-Type` 时默认 `application/json` |
| `https.PostMultipart(url, fileName, fileData, timeout)` | `string, string, bytes, int` | `code, data` | 发送二进制安全 `multipart/form-data` 文件上传（字段名 `file`），自动识别常见文件 MIME |

```lua
-- 1. GET 请求
local code, data = https.Get("https://example.com", 5000)
if code == 200 then print("GET 成功:", #data, "bytes") end

-- 2. POST JSON + 自定义请求头
local code2, resp2 = https.Post(
    "https://httpbin.org/post",
    '{"name":"张三","age":25}',
    { ["Authorization"] = "Bearer your-token" },
    10000
)

-- 3. Multipart 上传文件
local imgBytes = files.ReadBytes("/sdcard/image.jpg")
local code3, resp3 = https.PostMultipart("https://httpbin.org/post", "image.jpg", imgBytes, 10000)
```

---

## 十四、悬浮 HUD 显示（`hud` 模块）

`hud` 模块提供多实例、点击穿透（不阻塞游戏/App 触摸操作）、多色富文本悬浮条显示，支持 Android 7~16 全版本，且外壳退出时自动卸载零残留：

| 函数 | 参数 | 返回值 | 说明 |
|---|---|---|---|
| `hud.New(displayId?)` | `int?` | `HUD` | 创建一个新 HUD 实例（可同时创建多个独立实例） |
| `h:SetPosition(x1, y1, x2, y2)` | `int x4` | `HUD` | 设置左上角与右下角屏幕坐标 |
| `h:SetBackgroundColor(color)` | `string` | `HUD` | 设置背景色，支持 `#RRGGBB` 与带透明度 `#RRGGBBAA`（如 `#00000080` 半透明黑） |
| `h:SetTextSize(size)` | `int` | `HUD` | 设置字体大小（推荐 `30~60`） |
| `h:SetText(items)` | `TextItem[]` | `HUD` | 设置多色文本数组 `{ { TextColor = "#00FF00", Text = "HP: " }, ... }` |
| `h:Show()` / `h:Hide()` | 无 | `HUD` | 显示 / 隐藏 HUD |
| `h:IsVisible()` | 无 | `bool` | 查询当前是否可见 |
| `h:Destroy()` / `hud.DestroyAll()` | 无 | `bool` | 销毁指定或全部 HUD 实例 |

```lua
local h = hud.New()
h:SetPosition(50, 700, 450, 750)
 :SetBackgroundColor("#3D000080")
 :SetTextSize(45)
 :Show()

for i = 1, 5 do
    h:SetText({
        { TextColor = "#00FF00", Text = "当前时间: " },
        { TextColor = "#FFFFFF", Text = os.date("%Y-%m-%d %H:%M:%S") },
    })
    utils.Sleep(1000)
end
h:Destroy()
```

---

## 十五、多媒体（`media` 模块）

| 函数 | 参数 | 返回值 | 说明 |
|---|---|---|---|
| `media.ScanFile(path)` | `string` | `bool, err?` | 将图片/视频/音频文件扫描入 Android 系统媒体库（优先 MediaProvider `scan_file`，回退 `MediaScannerConnection` 与广播，全版本 Android 7~16 有效） |
| `media.PlayMP3(path)` | `string` | `bool, err?` | 原生 `MediaPlayer` 异步播放 MP3/WAV/OGG/M4A，播完或进程退出自动释放零泄漏 |
| `media.StopAudio()` | 无 | `bool` | 停止当前正在播放的音频 |
| `media.SendSMS(number, message)` | `string, string` | `bool, err?` | 通过 `SmsManager` 发送短信（自动支持长短信与中文分片，需设备具备 SIM 卡与短信权限） |

```lua
media.ScanFile("/sdcard/1.png")
media.PlayMP3("/sdcard/music.mp3")
media.SendSMS("10086", "Hello AutoPlay")
```

---

## 十六、飞桨文字识别（`ppocr` 模块 · PP-OCRv5 / PP-OCRv6）

`ppocr` 模块基于 **Tencent NCNN (FP16 + 静态 OpenMP 多核并行) + 纯 C++17 零 OpenCV DBNet 旋转框后处理与 CTC 解码**实现，全部推理引擎封装于独立外置动态库 `libautoplay_ppocr.so`（不增大 `autoplay` 热更新外壳体积），模型文件外置存放于 `/data/local/tmp/ppocr/{v5,v6}/`（对应本地 `dist/models/ppocr/{v5,v6}/`）：

- **`v5`**：官方 `PP-OCRv5_mobile`（18,383 字符全集，简繁中/英/日/数字/符号，总模型约 10.6 MB，超低延迟）
- **`v6`**：官方 `PP-OCRv6_small`（PPLCNetV4 架构，18,708 字符全集，FP16 压缩总模型约 15.5 MB，更高复杂场景与小字识别精度）
- **零拷贝对接**：`ocr:Ocr(...)` 与 `ocr:OcrFromImage(img, ...)` 直接读取 `images` 实时 H.264 帧缓冲裸指针与 `stride`，无 PNG 编解码与像素拷贝开销，同时原生支持主屏与虚拟屏（`displayId`）！

### Result 结构体字段

| 字段 | 类型 | 说明 |
|---|---|---|
| `X` | `int` | 识别区域左上角 X 坐标（屏幕绝对坐标） |
| `Y` | `int` | 识别区域左上角 Y 坐标（屏幕绝对坐标） |
| `Width` | `int` | 识别区域宽度 |
| `Height` | `int` | 识别区域高度 |
| `Label` | `string` | 识别出的 UTF-8 文本内容 |
| `Score` | `number` | 识别置信度（`0.0 ~ 1.0`） |
| `CenterX` | `int` | 识别区域中心点 X 坐标（可直接传入 `motion.Click`） |
| `CenterY` | `int` | 识别区域中心点 Y 坐标 |

### 函数列表

| 函数 | 参数 | 返回值 | 说明 |
|---|---|---|---|
| `ppocr.New(version, modelDir?, threads?)` | `string, string?, int?` | `Ppocr \| nil, err?` | 创建 PP-OCR 实例；`version` 支持 `"v5"` 或 `"v6"` |
| `ocr:Ocr(x1, y1, x2, y2, colorStr, displayId?)` | `int x4, string, int?` | `Result[]` | 对屏幕指定区域执行 OCR（`x2/y2=0` 表示屏幕最大宽高；`colorStr` 如 `"000000"`、`"FFFFFF-101010"` 或 `""`；支持虚拟屏 `displayId`） |
| `ocr:OcrFromImage(img, colorStr)` | `Image, string` | `Result[]` | 对 `images` 图像对象零拷贝执行 OCR |
| `ocr:OcrFromBase64(b64, colorStr)` | `string, string` | `Result[]` | 对 Base64 图片字符串执行 OCR |
| `ocr:OcrFromPath(path, colorStr)` | `string, string` | `Result[]` | 对本地图片路径执行 OCR |
| `ocr:Close()` | 无 | 无 | 释放 OCR 实例及模型内存（GC 回收时也会自动释放） |

```lua
local ocr, err = ppocr.New("v6")
if ocr == nil then
    print("OCR 初始化失败:", err)
    return
end

-- 1. 全屏识别（不过滤颜色）
for _, item in ipairs(ocr:Ocr(0, 0, 0, 0, "")) do
    print(string.format("[%s] score=%.3f center=(%d,%d)", item.Label, item.Score, item.CenterX, item.CenterY))
end

-- 2. 按颜色过滤识别（例如只识别偏色 ±101010 的纯黑文字，抗锯齿高对比度预处理）
local blackTexts = ocr:Ocr(0, 0, 0, 0, "000000-101010", 0)

-- 3. 从图像对象 / 文件 / Base64 识别
local img = images.ReadFromPath("/sdcard/screenshot.png")
local r1 = ocr:OcrFromImage(img, "")
local r2 = ocr:OcrFromPath("/sdcard/screenshot.png", "000000")
local r3 = ocr:OcrFromBase64(images.EncodeToBase64(img, "png", 100), "")

ocr:Close()
```

---

## 十七、YOLO 目标检测（`yolo` 模块 · YOLOv5 / YOLOv8）

`yolo` 模块与 `ppocr` 模块共同复用独立的共享推理底座 **`libncnn.so`**（部署于 `/data/local/tmp/libncnn.so`），业务库 **`libautoplay_yolo.so`** 仅约百余 KB、零 OpenCV 依赖，支持热更新极速下发：

- 自动兼容 **YOLOv5 / YOLOv8** 的 Ultralytics / PNNX 单输出头导出（`[4+C, N]` / `[N, 4+C]` / `[N, 5+C]`）以及经典三头多尺度导出（stride `8/16/32`）。
- 零拷贝直读 `images` 实时 H.264 帧缓冲与 `Image` 裸指针，支持主屏与虚拟屏（`displayId`）。

### Result 结构体字段

| 字段 | 类型 | 说明 |
|---|---|---|
| `X` / `Y` | `int` | 检测框左上角坐标（屏幕绝对坐标） |
| `Width` / `Height` | `int` | 检测框宽度与高度 |
| `Label` | `string` | 类别标签名 |
| `Score` | `number` | 置信度（`0.0 ~ 1.0`） |
| `CenterX` / `CenterY` | `int` | 检测框中心坐标（可直接传入 `motion.Click`） |

### 函数列表

| 函数 | 参数 | 返回值 | 说明 |
|---|---|---|---|
| `yolo.New(version, cpuThreadNum, paramPath, binPath, labels, confThresh?, nmsThresh?, inputSize?)` | `string, int, string, string, string\|table, ...` | `Yolo \| nil, err?` | 加载 YOLOv5 (`"v5"`) 或 YOLOv8 (`"v8"`) NCNN 模型 |
| `detector:Detect(x1, y1, x2, y2, displayId?)` | `int x4, int?` | `Result[]` | 对屏幕指定区域执行目标检测（`x2/y2=0` 表示全屏，支持虚拟屏） |
| `detector:DetectFromImage(img)` | `Image` | `Result[]` | 对 `images` 图像对象零拷贝检测 |
| `detector:DetectFromBase64(b64)` | `string` | `Result[]` | 对 Base64 图片检测 |
| `detector:DetectFromPath(path)` | `string` | `Result[]` | 对本地图片路径检测 |
| `detector:Close()` | 无 | 无 | 释放 YOLO 模型资源（GC 回收时也会自动释放） |

```lua
local param = files.Path("/data/local/tmp/model.param")
local bin = files.Path("/data/local/tmp/model.bin")
local detector, err = yolo.New("v8", 4, param, bin, "person,bicycle,car")
if detector == nil then
    print("模型加载失败:", err)
    return
end

for _, item in ipairs(detector:Detect(0, 0, 0, 0)) do
    print(string.format("%s %.2f @ (%d,%d)", item.Label, item.Score, item.CenterX, item.CenterY))
end

local r1 = detector:DetectFromPath("/sdcard/photo.png")
local r2 = detector:DetectFromImage(images.ReadFromPath("/sdcard/photo.jpg"))
detector:Close()
```

---

## 十八、多线程并发（`thread.*`）

平台内置真 OS 级多线程引擎：每个工作线程运行独立的 LuaJIT 虚拟机，共享全部 AutoPlay 底层能力（`DexBridge`、`images`、`ppocr`、`yolo`、`motion`、`uiacc`、`https`、`files` 等均已做线程安全保护），并支持**闭包外层 `local` 变量自动值捕获**、**跨线程共享 KV**、**可重入互斥锁 `Lock`**、**阻塞消息通道 `Channel`** 以及 **< 1 ms 立即唤醒的协同中断**。

### 核心 API

| 函数 | 说明 |
| :--- | :--- |
| `thread.start(fn_or_code [, ...]) -> Thread` | 在新 OS 线程执行 Lua 函数或代码串，自动捕获外层 `local`（含表 / `Lock` / `Channel`）并透传参数 |
| `thread.startFile(path [, ...]) -> Thread` | 在新 OS 线程运行指定 `.lua` 脚本文件 |
| `thread.id() -> int` | 当前线程 ID（主线程 `0`，工作线程 `1, 2, ...`） |
| `thread.isInterrupted() -> bool` | 查询当前线程是否收到中断信号 |
| `thread.stop(tid_or_thread) -> bool` | 中断指定线程（立即唤醒 `sleep()` 与通道等待） |
| `thread.stopAll() -> int` | 中断并等待所有后台线程退出 |
| `thread.waitAll([timeoutMs]) -> bool` | 等待所有活跃线程完成 |
| `thread.count() / thread.list()` | 查询活跃线程数量 / ID 列表 |
| `t:id() / t:isAlive() / t:stop() / t:join([ms]) / t:error()` | `Thread` 句柄方法；`t:join()` 返回 `(ok, 返回值...)` |
| `thread.set(k, v) / thread.get(k [, def]) / thread.del(k) / thread.clear()` | 线程安全共享 KV（支持任意嵌套表） |
| `thread.atomicAdd(k [, delta]) -> number` | 原子增减计数器并返回新值 |
| `local lk = thread.lock([name])` | 可重入互斥锁，提供 `lk:lock()` / `lk:tryLock([ms])` / `lk:unlock()` / `lk:with(fn)` |
| `local ch = thread.channel([name [, cap]])` | 线程安全阻塞队列，提供 `ch:push(v [, ms])` / `ch:pop([ms])` / `ch:tryPop()` / `ch:size()` / `ch:clear()` / `ch:close()` |

### 实战示例：后台弹窗监听 + 生产者-消费者并发
```lua
local ch = thread.channel("jobs", 16)
local lk = thread.lock("click_lock")

-- 后台监听线程：每秒检测异常弹窗
local watcher = thread.start(function()
    while not thread.isInterrupted() do
        local btn = uiacc.New(0):Text("我知道了"):FindOnce()
        if btn then
            lk:with(function() btn:Click() end)
        end
        sleep(1000)
    end
end)

-- 消费者工作线程：接收通道任务并统计完成数
local worker = thread.start(function(tag)
    while not thread.isInterrupted() do
        local job, ok = ch:pop(500)
        if not ok then
            if ch:isClosed() then break end
        else
            local seq = thread.atomicAdd("done_cnt", 1)
            utils.LogI(tag, "处理任务 #" .. seq .. ": " .. job.name)
        end
    end
    return thread.get("done_cnt", 0)
end, "WorkerA")

for i = 1, 5 do
    ch:push({ name = "任务" .. i })
end
ch:close()

local ok, total = worker:join(5000)
print("任务完成:", ok, total)

watcher:stop()
watcher:join()
```

---

## 十九、常见问题排查

1. **如何确认壳子死后 DEX 不会残留**：外壳内置 `prctl(PR_SET_PDEATHSIG, SIGTERM)` + `stdin` 管道 EOF 双保险；无论是正常退出、`Ctrl+C` 还是 `kill -9`，DEX 都会在毫秒内自动释放所有按下的手指、卸载所有浮窗与 HUD 并断开 `UiAutomation` 退出。
2. **虚拟屏（`displayId > 0`）节点查询为空**：Android 系统在 API 30（Android 11）起才提供 `getWindowsOnAllDisplays()`，操作虚拟屏节点需确保设备系统 ≥ Android 11，且目标应用已启动在该 `displayId` 上。
