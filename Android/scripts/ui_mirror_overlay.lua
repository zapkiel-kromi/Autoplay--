-- ============================================================================
-- AutoPlay 隐私黑屏透视镜像脚本 (UI Mirror Overlay - 极速双线程流水线 Canvas 版)
-- 适用场景：投屏(scrcpy 等)打开 Spotify 等带 FLAG_SECURE 黑屏保护的登录页时，
--           全速并发读取免无障碍节点快照 (uiacc.Snapshot) 并通过异步渲染线程驱动
--           原生点击穿透画布 (hud.DrawCanvas) 1:1 还原界面，点击 100% 穿透到底层应用。
--
-- 极速刷新优化：
--   1. 帧预算节拍器：默认 16ms 帧预算（~60Hz 目标），消除旧版固定 +100ms 叠加延迟
--   2. 采集/绘制双线程并发：主线程连续抓取快照，独立渲染线程并发下发 DrawCanvas（最新帧覆盖，零积压）
--   3. 指纹前置短路：画面未变化时在 O(N) 指纹阶段直接短路，跳过全部几何构建与跨进程绘制
--   4. 动态活跃加速：检测到打字/滑动/焦点变化后自动维持满速突发采样，静止后自动微降功耗
--
-- 可选启动参数：
--   --pkg <包名>        仅在指定包名处于前台时绘制（默认全应用自动镜像）
--   --interval <毫秒>   目标帧预算间隔，默认 16ms（支持设为 0 持续满速轮询）
--   --alpha <0~255>     背景遮罩不透明度，默认 228 (投屏黑屏下对比度清晰)
--   --no-ime            不叠绘软键盘（若投屏时软键盘本身可见可开启，进一步减少节点量）
-- ============================================================================

if io and io.stdout and io.stdout.setvbuf then
    pcall(io.stdout.setvbuf, io.stdout, "line")
end

local ONLY_PKG = nil
local REFRESH_MS = 16
local BG_ALPHA = 228
local DRAW_IME = true

if type(arg) == "table" then
    local i = 1
    while arg[i] do
        if arg[i] == "--pkg" and arg[i + 1] then
            ONLY_PKG = tostring(arg[i + 1])
            i = i + 2
        elseif arg[i] == "--interval" and arg[i + 1] then
            REFRESH_MS = math.max(0, math.floor(tonumber(arg[i + 1]) or 16))
            i = i + 2
        elseif arg[i] == "--alpha" and arg[i + 1] then
            BG_ALPHA = math.max(0, math.min(255, math.floor(tonumber(arg[i + 1]) or 228)))
            i = i + 2
        elseif arg[i] == "--no-ime" then
            DRAW_IME = false
            i = i + 1
        else
            i = i + 1
        end
    end
end

-- 高精度单调时钟（用于精确扣除 Snapshot 自身耗时，消除额外休眠等待）
local now_ms = nil
local ok_ffi, ffi = pcall(require, "ffi")
if ok_ffi and ffi then
    local ok_cdef = pcall(function()
        ffi.cdef([[
        struct ap_mirror_timespec { long tv_sec; long tv_nsec; };
        int clock_gettime(int clk_id, struct ap_mirror_timespec *tp);
        ]])
    end)
    if ok_cdef then
        local ts = ffi.new("struct ap_mirror_timespec")
        now_ms = function()
            ffi.C.clock_gettime(1, ts)
            return tonumber(ts.tv_sec) * 1000.0 + tonumber(ts.tv_nsec) / 1e6
        end
    end
end
if not now_ms then
    now_ms = function()
        return os.clock() * 1000.0
    end
end

local SELF_PKG = ""
pcall(function()
    if app and app.SelfPackage then
        SELF_PKG = app.SelfPackage() or ""
    end
end)

local STOP_BTN_TEXT = "■ 停止"

local sw, sh, dpi = device.GetDisplayInfo(0)
if not sw or not sh or sw <= 0 or sh <= 0 then
    sw, sh, dpi = 1080, 2400, 420
end
local scale = math.max(1.0, ((dpi and dpi > 0) and (dpi / 160.0) or (sw / 360.0)))

local function dp(v)
    return math.floor(v * scale + 0.5)
end

local function detect_safe_top_y()
    -- 默认适配全面屏/挖孔屏状态栏高度，防止顶部停止按钮落入系统下拉通知栏拦截区
    local fallback_top = (sh / math.max(1, sw) >= 1.95) and dp(42) or dp(28)
    if utils and type(utils.Shell) == "function" then
        local ok_sh, out = pcall(utils.Shell, "dumpsys window windows 2>/dev/null | grep -m1 -E 'statusBars|StatusBar'")
        if ok_sh and type(out) == "string" and out ~= "" then
            -- 解析类似 frame=[0,0][1080,118] 的状态栏底边高度
            local _, _, _, btm = string.match(out, "%[%s*(%d+)%s*,%s*(%d+)%s*%]%[%s*(%d+)%s*,%s*(%d+)%s*%]")
            local sb_h = tonumber(btm)
            if sb_h and sb_h >= dp(18) and sb_h <= dp(72) then
                return sb_h + dp(4)
            end
        end
    end
    return fallback_top
end

local stop_w = dp(96)
local stop_h = dp(34)
local stop_x = math.floor((sw - stop_w) * 0.5)
local stop_y = detect_safe_top_y()
local stop_page = nil

local function refresh_display_metrics()
    local nw, nh, ndpi = device.GetDisplayInfo(0)
    if nw and nh and nw > 0 and nh > 0 then
        local changed = (nw ~= sw or nh ~= sh)
        sw, sh = nw, nh
        if ndpi and ndpi > 0 then dpi = ndpi end
        scale = math.max(1.0, ((dpi and dpi > 0) and (dpi / 160.0) or (sw / 360.0)))
        stop_w = dp(96)
        stop_h = dp(34)
        stop_x = math.floor((sw - stop_w) * 0.5)
        if changed then
            stop_y = detect_safe_top_y()
            if stop_page then
                pcall(function() stop_page:show(false, stop_x, stop_y, false) end)
            end
        end
    end
end

local function clamp(v, lo, hi)
    if v < lo then return lo end
    if v > hi then return hi end
    return v
end

local function to_hex2(n)
    return string.format("%02X", clamp(math.floor(n + 0.5), 0, 255))
end

local function is_ignored_pkg(pkg)
    if not pkg or pkg == "" then return false end
    if pkg == "com.autoplay.uihost" then return true end
    if pkg == "com.android.systemui" then return true end
    if pkg == "com.android.shell" then return true end
    if SELF_PKG ~= "" and pkg == SELF_PKG then return true end
    return false
end

local function is_ime_pkg(pkg)
    if not pkg or pkg == "" then return false end
    local l = string.lower(pkg)
    return string.find(l, "inputmethod", 1, true) ~= nil
        or string.find(l, "gboard", 1, true) ~= nil
        or string.find(l, "latin", 1, true) ~= nil
        or string.find(l, "keyboard", 1, true) ~= nil
        or string.find(l, "sogou", 1, true) ~= nil
        or string.find(l, "baidu.input", 1, true) ~= nil
        or string.find(l, "iflytek", 1, true) ~= nil
        or string.find(l, "ime", 1, true) ~= nil
end

local function lower_contains(hay, needle)
    if not hay or hay == "" then return false end
    return string.find(string.lower(hay), needle, 1, true) ~= nil
end

local PRIMARY_KEYS = {
    "log in", "login", "sign in", "continue", "next", "sign up", "submit",
    "登录", "登陆", "继续", "下一步", "注册", "提交", "确定", "确认", "完成", "允许"
}

local function is_primary_cta(label)
    if not label or label == "" then return false end
    local l = string.lower(label)
    if string.find(l, "google", 1, true)
        or string.find(l, "facebook", 1, true)
        or string.find(l, "apple", 1, true)
        or string.find(l, "phone", 1, true)
        or string.find(l, "手机", 1, true)
        or string.find(l, "forgot", 1, true)
        or string.find(l, "忘记", 1, true)
        or string.find(l, "without password", 1, true) then
        return false
    end
    for i = 1, #PRIMARY_KEYS do
        if string.find(l, PRIMARY_KEYS[i], 1, true) then
            return true
        end
    end
    return false
end

local function icon_glyph_for(desc, id)
    local d = string.lower((desc or "") .. " " .. (id or ""))
    if string.find(d, "back", 1, true)
        or string.find(d, "navigate up", 1, true)
        or string.find(d, "返回", 1, true) then
        return "←"
    end
    if string.find(d, "close", 1, true)
        or string.find(d, "dismiss", 1, true)
        or string.find(d, "clear", 1, true)
        or string.find(d, "关闭", 1, true)
        or string.find(d, "清除", 1, true) then
        return "✕"
    end
    if string.find(d, "password", 1, true)
        or string.find(d, "visibility", 1, true)
        or string.find(d, "show", 1, true)
        or string.find(d, "hide", 1, true)
        or string.find(d, "密码", 1, true) then
        return "👁"
    end
    if string.find(d, "search", 1, true) or string.find(d, "搜索", 1, true) then
        return "⌕"
    end
    if string.find(d, "more", 1, true) or string.find(d, "menu", 1, true) then
        return "⋮"
    end
    if desc and desc ~= "" then
        return desc
    end
    return "○"
end

local function rect_contains(outer, inner)
    return inner.l >= outer.l - 4
        and inner.t >= outer.t - 4
        and inner.r <= outer.r + 4
        and inner.b <= outer.b + 4
end

local function rect_same(a, b)
    return math.abs(a.l - b.l) <= 3
        and math.abs(a.t - b.t) <= 3
        and math.abs(a.r - b.r) <= 3
        and math.abs(a.b - b.b) <= 3
end

local function normalize_node(obj)
    if type(obj) == "table" then
        local d = obj._d or obj
        if d.bounds then
            return d
        end
    end
    local ok, d = pcall(function()
        local b = obj:GetBounds()
        if not b then return nil end
        return {
            bounds = b,
            visible = true,
            packageName = obj:GetPackageName() or "",
            className = obj:GetClassName() or "",
            id = obj:GetId() or "",
            text = obj:GetText() or "",
            desc = obj:GetDesc() or "",
            hint = "",
            clickable = false,
            editable = lower_contains(obj:GetClassName() or "", "edittext"),
            checkable = false,
            checked = false,
            focused = false,
            password = false,
            enabled = true,
            childCount = 0,
            multiLine = false,
        }
    end)
    if ok then return d end
    return nil
end

local function collect_scene_nodes(raw_nodes, allow_invisible)
    local app_nodes = {}
    local ime_nodes = {}
    local active_pkg = ""
    local max_pkg_area = -1
    local focused_pkg = ""
    local has_target_pkg = false
    local root_bounds = nil

    for i = 1, #raw_nodes do
        local d = normalize_node(raw_nodes[i])
        if d and (allow_invisible or d.visible ~= false) and d.bounds then
            local b = d.bounds
            local l = math.max(0, b.Left or b.left or 0)
            local t = math.max(0, b.Top or b.top or 0)
            local r = math.min(sw, b.Right or b.right or 0)
            local bt = math.min(sh, b.Bottom or b.bottom or 0)
            local w = r - l
            local h = bt - t
            local pkg = d.packageName or ""

            local is_self_stop_btn = (d.text == STOP_BTN_TEXT)
                or (pkg == "android" and l >= stop_x - dp(4) and r <= stop_x + stop_w + dp(4) and bt <= stop_y + stop_h + dp(36))

            if w >= 6 and h >= 6 and not is_ignored_pkg(pkg) and not is_self_stop_btn then
                local is_ime = is_ime_pkg(pkg)
                if is_ime then
                    if DRAW_IME then
                        ime_nodes[#ime_nodes + 1] = {
                            l = l, t = t, r = r, b = bt, w = w, h = h,
                            text = d.text or "",
                            desc = d.desc or "",
                        }
                    end
                else
                    local item = {
                        l = l, t = t, r = r, b = bt, w = w, h = h,
                        pkg = pkg,
                        cls = d.className or "",
                        id = d.id or "",
                        text = d.text or "",
                        desc = d.desc or "",
                        hint = d.hint or "",
                        clickable = d.clickable == true,
                        editable = d.editable == true,
                        checkable = d.checkable == true,
                        checked = d.checked == true,
                        focused = d.focused == true,
                        password = d.password == true,
                        enabled = d.enabled ~= false,
                        childCount = d.childCount or 0,
                        multiLine = d.multiLine == true,
                    }
                    app_nodes[#app_nodes + 1] = item
                    local area = w * h
                    if pkg ~= "" then
                        if item.focused and focused_pkg == "" then
                            focused_pkg = pkg
                        end
                        if area > max_pkg_area then
                            max_pkg_area = area
                            active_pkg = pkg
                        end
                        if ONLY_PKG and pkg == ONLY_PKG then
                            has_target_pkg = true
                        end
                    end
                    if not root_bounds or (area > root_bounds.w * root_bounds.h) then
                        root_bounds = item
                    end
                end
            end
        end
    end

    if focused_pkg ~= "" and (not ONLY_PKG or focused_pkg == ONLY_PKG) then
        active_pkg = focused_pkg
    elseif has_target_pkg and ONLY_PKG then
        active_pkg = ONLY_PKG
    end

    return app_nodes, ime_nodes, active_pkg, root_bounds, has_target_pkg
end

local function build_scene(raw_nodes, prev_fp)
    local app_nodes, ime_nodes, active_pkg, root_bounds, has_target_pkg = collect_scene_nodes(raw_nodes, false)
    if #app_nodes == 0 and #ime_nodes == 0 and #raw_nodes > 0 then
        app_nodes, ime_nodes, active_pkg, root_bounds, has_target_pkg = collect_scene_nodes(raw_nodes, true)
    end

    if ONLY_PKG and (not has_target_pkg) and active_pkg ~= ONLY_PKG then
        return nil, active_pkg, 0, "SKIP:" .. active_pkg
    end
    if #app_nodes == 0 and #ime_nodes == 0 then
        return {}, active_pkg, 0, "EMPTY"
    end

    -- O(N) 快速帧指纹计算：若与上一帧一致则立即短路返回，零分配、零几何遍历
    local fp_parts = { active_pkg, #app_nodes, #ime_nodes }
    local idx = 3
    for i = 1, #app_nodes do
        local n = app_nodes[i]
        local flags = (n.focused and 4 or 0) + (n.checked and 2 or 0) + (n.enabled and 1 or 0)
        idx = idx + 1
        fp_parts[idx] = n.l .. "," .. n.t .. "," .. n.r .. "," .. n.b .. "|" .. n.text .. "|" .. n.desc .. "|" .. n.hint .. "|" .. flags
    end
    for i = 1, #ime_nodes do
        local n = ime_nodes[i]
        idx = idx + 1
        fp_parts[idx] = "K" .. n.l .. "," .. n.t .. "," .. n.r .. "," .. n.b .. "|" .. n.text .. "|" .. n.desc
    end
    local fingerprint = table.concat(fp_parts, ";")
    if fingerprint == prev_fp then
        return "UNCHANGED", active_pkg, #app_nodes, fingerprint
    end

    local cmds = {}
    local inv_screen_area = 1.0 / math.max(1, sw * sh)

    -- Pass 1: 应用主区域深色画布背景
    local bg_hex = "#101218" .. to_hex2(BG_ALPHA)
    if root_bounds then
        cmds[#cmds + 1] = {
            type = "rect",
            x1 = root_bounds.l, y1 = root_bounds.t,
            x2 = root_bounds.r, y2 = root_bounds.b,
            fill = bg_hex,
            radius = 0,
        }
    else
        cmds[#cmds + 1] = {
            type = "rect",
            x1 = 0, y1 = 0, x2 = sw, y2 = sh,
            fill = bg_hex,
            radius = 0,
        }
    end

    local primary_buttons = {}
    local drawn_rects = {}

    local function find_inner_text(parent)
        if parent.text ~= "" then return parent.text end
        for j = 1, #app_nodes do
            local c = app_nodes[j]
            if c ~= parent and rect_contains(parent, c) and c.text ~= "" then
                return c.text
            end
        end
        if parent.desc ~= "" then return parent.desc end
        for j = 1, #app_nodes do
            local c = app_nodes[j]
            if c ~= parent and rect_contains(parent, c) and c.desc ~= "" then
                return c.desc
            end
        end
        return ""
    end

    local function has_renderable_text_child(parent)
        for j = 1, #app_nodes do
            local c = app_nodes[j]
            if c ~= parent and rect_contains(parent, c) then
                local c_edit = c.editable or lower_contains(c.cls, "edittext")
                local c_area = (c.w * c.h) * inv_screen_area
                local clbl = (c.text ~= "" and c.text) or ((c.childCount == 0 and c_area < 0.25) and c.desc or "")
                if (not c_edit) and (not c.checkable) and clbl ~= "" then
                    return true
                end
            end
        end
        return false
    end

    local function is_inside_primary(node)
        for k = 1, #primary_buttons do
            if rect_contains(primary_buttons[k], node) then
                return true
            end
        end
        return false
    end

    -- Pass 2: 卡片/分组容器的微弱边框
    for i = 1, #app_nodes do
        local n = app_nodes[i]
        local is_edit = n.editable or lower_contains(n.cls, "edittext")
        if not is_edit and not n.clickable and not n.checkable and n.childCount > 0 then
            local area_ratio = (n.w * n.h) * inv_screen_area
            if area_ratio > 0.04 and area_ratio < 0.72 and n.w >= dp(120) and n.h >= dp(48) and n.h < sh * 0.65 then
                local dup = false
                for k = 1, #drawn_rects do
                    if rect_same(drawn_rects[k], n) then dup = true; break end
                end
                if not dup then
                    drawn_rects[#drawn_rects + 1] = n
                    cmds[#cmds + 1] = {
                        type = "rect",
                        x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                        fill = "#181C2455",
                        stroke = "#2E354588",
                        strokeWidth = math.max(1, dp(1)),
                        radius = dp(10),
                    }
                end
            end
        end
    end

    -- Pass 3: 交互控件（输入框 / 按钮 / 勾选框 / 图标按钮）
    local consumed_text_rects = {}
    local function mark_text_consumed(rect)
        consumed_text_rects[#consumed_text_rects + 1] = rect
    end
    local function is_text_consumed(node)
        for k = 1, #consumed_text_rects do
            if rect_contains(consumed_text_rects[k], node) then
                return true
            end
        end
        return false
    end

    for i = 1, #app_nodes do
        local n = app_nodes[i]
        local is_edit = n.editable or lower_contains(n.cls, "edittext")
        local is_btn_cls = lower_contains(n.cls, "button")
        local is_img_cls = lower_contains(n.cls, "image")
        local area_ratio = (n.w * n.h) * inv_screen_area

        if is_edit then
            local show_text = n.text
            local text_color = "#FFFFFFFF"
            if show_text == "" then
                local ph = (n.hint ~= "" and n.hint) or n.desc
                if ph == "" then
                    ph = n.password and "密码 / Password" or "输入框"
                end
                if n.focused then
                    show_text = "|  " .. ph
                    text_color = "#A7F3D0FF"
                else
                    show_text = ph
                    text_color = "#8E96A4FF"
                end
            elseif n.focused then
                show_text = show_text .. " |"
            end
            local border_col = n.focused and "#1DB954FF" or "#7C8594EE"
            local border_w = n.focused and dp(2.5) or dp(1.5)
            local ts = clamp(n.h * 0.34, dp(13), dp(20))

            cmds[#cmds + 1] = {
                type = "rect",
                x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                fill = "#242934F5",
                stroke = border_col,
                strokeWidth = border_w,
                radius = math.min(dp(8), n.h * 0.22),
                text = show_text,
                textColor = text_color,
                textSize = ts,
                align = "left",
                padH = dp(14),
                bold = false,
                multiLine = n.multiLine,
            }
            mark_text_consumed(n)

        elseif n.checkable then
            local box_sz = clamp(math.min(n.w, n.h) * 0.58, dp(18), dp(28))
            local bx1 = n.l + dp(6)
            local by1 = n.t + (n.h - box_sz) * 0.5
            cmds[#cmds + 1] = {
                type = "rect",
                x1 = bx1, y1 = by1, x2 = bx1 + box_sz, y2 = by1 + box_sz,
                fill = n.checked and "#1DB954FF" or "#222630EE",
                stroke = n.checked and "#1DB954FF" or "#8E96A4FF",
                strokeWidth = dp(1.5),
                radius = dp(5),
                text = n.checked and "✓" or "",
                textColor = "#0B0E11FF",
                textSize = box_sz * 0.78,
                align = "center",
                bold = true,
            }
            local lbl = (n.text ~= "" and n.text) or n.desc
            if lbl ~= "" and n.w > box_sz + dp(30) then
                cmds[#cmds + 1] = {
                    type = "rect",
                    x1 = bx1 + box_sz + dp(10), y1 = n.t, x2 = n.r, y2 = n.b,
                    text = lbl,
                    textColor = "#E5E7EBFF",
                    textSize = clamp(n.h * 0.36, dp(13), dp(18)),
                    align = "left",
                    padH = dp(4),
                }
                mark_text_consumed(n)
            end

        elseif (n.clickable or is_btn_cls) and area_ratio < 0.28 and n.h <= dp(120) then
            local inner_label = find_inner_text(n)
            local defer_child_text = has_renderable_text_child(n)
            local is_small_icon = (n.w <= dp(64) and n.h <= dp(64)) or (is_img_cls and n.w <= dp(80) and n.h <= dp(80))

            if is_small_icon then
                local glyph = icon_glyph_for(n.desc ~= "" and n.desc or n.text, n.id)
                local rad = math.min(n.w, n.h) * 0.5
                local is_short = (#glyph <= 4)
                cmds[#cmds + 1] = {
                    type = "rect",
                    x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                    fill = "#242936D8",
                    stroke = "#6B7280BB",
                    strokeWidth = math.max(1, dp(1)),
                    radius = rad,
                    text = glyph,
                    textColor = "#F3F4F6FF",
                    textSize = is_short and clamp(math.min(n.w, n.h) * 0.48, dp(14), dp(24)) or clamp(n.h * 0.28, dp(10), dp(14)),
                    align = "center",
                    padH = dp(4),
                    bold = is_short,
                }
                mark_text_consumed(n)

            elseif is_primary_cta(inner_label) then
                primary_buttons[#primary_buttons + 1] = n
                local rad = math.min(n.h * 0.5, dp(28))
                cmds[#cmds + 1] = {
                    type = "rect",
                    x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                    fill = n.enabled and "#1DB954F2" or "#1DB95477",
                    stroke = "#1ED760FF",
                    strokeWidth = math.max(1, dp(1)),
                    radius = rad,
                    text = (not defer_child_text) and inner_label or "",
                    textColor = "#0B0E11FF",
                    textSize = clamp(n.h * 0.34, dp(14), dp(20)),
                    align = "center",
                    bold = true,
                }
                if not defer_child_text then
                    mark_text_consumed(n)
                end

            elseif n.w >= dp(88) and n.h >= dp(34) then
                local rad = math.min(n.h * 0.5, dp(26))
                cmds[#cmds + 1] = {
                    type = "rect",
                    x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                    fill = "#1E222CEB",
                    stroke = "#727A88CC",
                    strokeWidth = math.max(1.5, dp(1.2)),
                    radius = rad,
                    text = (not defer_child_text) and inner_label or "",
                    textColor = "#F3F4F6FF",
                    textSize = clamp(n.h * 0.32, dp(13), dp(19)),
                    align = "center",
                    bold = true,
                }
                if not defer_child_text then
                    mark_text_consumed(n)
                end
            else
                cmds[#cmds + 1] = {
                    type = "rect",
                    x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                    fill = "#1DB9541A",
                    stroke = "#1DB95466",
                    strokeWidth = 1,
                    radius = dp(6),
                }
            end
        elseif is_img_cls and n.desc ~= "" and area_ratio < 0.15 then
            cmds[#cmds + 1] = {
                type = "rect",
                x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                fill = "#1DB95422",
                stroke = "#1DB95488",
                strokeWidth = 1,
                radius = math.min(n.w, n.h) * 0.25,
                text = n.desc,
                textColor = "#1ED760FF",
                textSize = clamp(n.h * 0.30, dp(11), dp(18)),
                align = "center",
                bold = true,
            }
            mark_text_consumed(n)
        end
    end

    -- Pass 4: 文本标签
    for i = 1, #app_nodes do
        local n = app_nodes[i]
        local is_edit = n.editable or lower_contains(n.cls, "edittext")
        local area_ratio = (n.w * n.h) * inv_screen_area
        local lbl = (n.text ~= "" and n.text) or ((n.childCount == 0 and area_ratio < 0.25) and n.desc or "")
        if not is_edit and not n.checkable and lbl ~= "" and not is_text_consumed(n) then
            local in_primary = is_inside_primary(n)
            local is_heading = (n.h >= dp(36) and #lbl <= 40 and not n.clickable)
            local is_multiline = n.multiLine or (#lbl > 26 and n.h >= dp(36))
            local ts
            if is_multiline then
                ts = clamp(dp(14), dp(12), dp(18))
            elseif is_heading then
                ts = clamp(n.h * 0.56, dp(18), dp(30))
            else
                ts = clamp(n.h * 0.46, dp(12), dp(22))
            end

            local align = "left"
            if in_primary or math.abs((n.l + n.r) * 0.5 - sw * 0.5) < sw * 0.08 then
                align = "center"
            end

            local tc = "#F3F4F6FF"
            if in_primary then
                tc = "#0B0E11FF"
            elseif not n.enabled then
                tc = "#6B7280FF"
            elseif n.clickable then
                tc = "#6EE7B7FF"
            end

            cmds[#cmds + 1] = {
                type = "rect",
                x1 = n.l, y1 = n.t, x2 = n.r, y2 = n.b,
                text = lbl,
                textColor = tc,
                textSize = ts,
                align = align,
                padH = dp(4),
                bold = in_primary or is_heading,
                multiLine = is_multiline,
            }
        end
    end

    -- Pass 5: 软键盘 IME 窗口
    if DRAW_IME and #ime_nodes > 0 then
        local ime_root = ime_nodes[1]
        for i = 2, #ime_nodes do
            if ime_nodes[i].w * ime_nodes[i].h > ime_root.w * ime_root.h then
                ime_root = ime_nodes[i]
            end
        end
        cmds[#cmds + 1] = {
            type = "rect",
            x1 = ime_root.l, y1 = ime_root.t, x2 = ime_root.r, y2 = ime_root.b,
            fill = "#14171FF0",
            stroke = "#374151CC",
            strokeWidth = dp(1),
        }
        for i = 1, #ime_nodes do
            local k = ime_nodes[i]
            local klbl = (k.text ~= "" and k.text) or k.desc
            if klbl ~= "" and k.w <= sw * 0.65 and k.h <= sh * 0.14 then
                cmds[#cmds + 1] = {
                    type = "rect",
                    x1 = k.l + dp(2), y1 = k.t + dp(2),
                    x2 = k.r - dp(2), y2 = k.b - dp(2),
                    fill = "#282E3CF2",
                    stroke = "#4B5563CC",
                    strokeWidth = 1,
                    radius = dp(6),
                    text = klbl,
                    textColor = "#F9FAFBFF",
                    textSize = clamp(k.h * 0.36, dp(12), dp(20)),
                    align = "center",
                    padH = dp(2),
                    bold = (#klbl <= 2),
                }
            end
        end
    end

    -- Pass 6: 顶部居中极简状态胶囊（位于状态栏空白区，下方紧接居中【■ 停止】按钮，避开系统电量图标与左右应用导航键）
    local short_pkg = active_pkg
    if #short_pkg > 22 then
        short_pkg = "..." .. string.sub(short_pkg, -19)
    end
    local pill_w = math.min(dp(205), math.floor(sw * 0.56))
    local pill_h = dp(20)
    local pill_x1 = math.floor((sw - pill_w) * 0.5)
    local pill_y1 = dp(3)
    cmds[#cmds + 1] = {
        type = "rect",
        x1 = pill_x1, y1 = pill_y1,
        x2 = pill_x1 + pill_w, y2 = pill_y1 + pill_h,
        fill = "#0D1117D9",
        stroke = "#1DB954CC",
        strokeWidth = 1.5,
        radius = pill_h * 0.5,
        text = string.format("● 极速穿透 | %s (%d)", short_pkg ~= "" and short_pkg or "idle", #app_nodes),
        textColor = "#A7F3D0FF",
        textSize = dp(9.5),
        align = "center",
        padH = dp(6),
        bold = true,
    }

    return cmds, active_pkg, #app_nodes, fingerprint
end

-- ==================== 异步最新帧覆盖渲染线程 & 顶部停止按钮 ====================
pcall(function()
    if ui and ui.closeAll then ui.closeAll() end
    if hud.DestroyAll then hud.DestroyAll() end
    if hud.ClearCanvas then hud.ClearCanvas(0, false) end
end)

local running = true
local stopping = false
local render_ch = nil
local err_ch = nil
local render_worker = nil

local use_async_render = (
    type(thread) == "table"
    and type(thread.start) == "function"
    and type(thread.channel) == "function"
)

if use_async_render then
    local ok_ch, ch1 = pcall(thread.channel, 4)
    local ok_ec, ch2 = pcall(thread.channel, 2)
    if ok_ch and ch1 and ok_ec and ch2 then
        render_ch = ch1
        err_ch = ch2
        local ok_th, worker = pcall(thread.start, function(c, ec)
            while not c:isClosed() do
                local pkt, got = c:pop(50)
                if got and type(pkt) == "table" then
                    -- 排空队列中已被覆盖的旧帧，始终只绘制最新一帧（零积压）
                    while true do
                        local newer, has_more = c:tryPop()
                        if not has_more then break end
                        if type(newer) == "table" then
                            pkt = newer
                        end
                    end
                    if c:isClosed() then break end
                    local mode = pkt.mode
                    if mode == "clear" then
                        pcall(hud.ClearCanvas, 0, false)
                    elseif mode == "draw" then
                        local cmds = pkt.cmds
                        if type(cmds) == "table" and #cmds > 0 then
                            local ok_call, draw_ok, draw_err = pcall(hud.DrawCanvas, cmds, 0)
                            if not ok_call then
                                pcall(function() ec:clear(); ec:push(tostring(draw_ok)) end)
                            elseif not draw_ok then
                                pcall(function() ec:clear(); ec:push(tostring(draw_err or "DrawCanvas returned false")) end)
                            end
                        end
                    end
                end
            end
        end, render_ch, err_ch)
        if ok_th and worker then
            render_worker = worker
        else
            use_async_render = false
            render_ch = nil
            err_ch = nil
        end
    else
        use_async_render = false
    end
end

local function stop_mirror(reason)
    if stopping then return end
    stopping = true
    running = false
    print("[UIMirror] " .. tostring(reason or "收到停止指令，正在清理透视层并退出..."))

    if render_ch then
        pcall(function()
            render_ch:clear()
            render_ch:close()
        end)
    end
    if err_ch then
        pcall(function() err_ch:close() end)
    end
    if render_worker then
        pcall(function() render_worker:stop() end)
        -- 仅在具备带超时 join 的 LuaJIT 运行时短暂等待，避免 AOT 无超时 join 卡住退出
        if type(thread) == "table" and type(thread.stopAll) == "function" then
            pcall(function() render_worker:join(200) end)
        end
        render_worker = nil
    end
    if type(thread) == "table" and type(thread.stopAll) == "function" then
        pcall(thread.stopAll)
    end
    if stop_page then
        local pg = stop_page
        stop_page = nil
        pcall(function() pg:destroy() end)
    end
    pcall(function()
        if ui and ui.closeAll then ui.closeAll() end
        if hud.ClearCanvas then hud.ClearCanvas(0, true) end
        if hud.DestroyAll then hud.DestroyAll() end
    end)
    pcall(function()
        if utils and utils.Toast then
            utils.Toast("已停止透视脚本", -1, -1, 1000)
        end
    end)
end

local function pump_stop_events()
    if ui and type(ui.pollEvents) == "function" then
        pcall(ui.pollEvents, 0)
    end
    -- 确保 AOT C++ 与 LuaJIT 均在单帧超时时也能无条件泵发一次顶部停止按钮点击事件
    sleep(0)
end

-- 先预挂载底层穿透画布 (AutoPlayCanvas_0)，再挂载顶部停止按钮，确保停止按钮始终位于最上层且可点击
pcall(hud.DrawCanvas, {
    { type = "rect", x1 = 0, y1 = 0, x2 = 1, y2 = 1, fill = "#00000000" }
}, 0)

if ui and type(ui.loadXml) == "function" then
    local stop_xml = string.format(
        '<layout id="ap_mirror_stop_bar" mode="absolute" w="%d" h="%d" x="%d" y="%d" showTitle="false" showBottom="false" bg="#EBDC2626">'
        .. '<button id="btn_stop" x="0" y="0" w="%d" h="%d" text="%s" textSize="13" textColor="#FFFFFFFF" bg="#00000000" padding="0,0,0,0"/>'
        .. '</layout>',
        stop_w, stop_h, stop_x, stop_y,
        stop_w, stop_h, STOP_BTN_TEXT
    )
    local ok_ui, page_or_err, xml_err = pcall(function() return ui.loadXml(stop_xml) end)
    if ok_ui and page_or_err then
        stop_page = page_or_err
        local on_stop_click = function()
            stop_mirror("用户点击顶部【停止】按钮，透视脚本已停止")
        end
        stop_page:onClick("btn_stop", on_stop_click)
        if type(ui.setOnClick) == "function" then
            pcall(ui.setOnClick, "btn_stop", on_stop_click)
        end
        stop_page:onClose(function()
            stop_mirror("顶部停止浮窗关闭，透视脚本已停止")
        end)
        stop_page:show(false, stop_x, stop_y, false)
    else
        print("[UIMirror] 顶部停止按钮挂载警告: " .. tostring(xml_err or page_or_err))
    end
end

local function submit_clear()
    if not running then return end
    if use_async_render and render_ch then
        render_ch:clear()
        render_ch:push({ mode = "clear" })
    else
        hud.ClearCanvas(0, false)
    end
end

local function submit_draw(cmds)
    if not running then return true, nil end
    if use_async_render and render_ch then
        render_ch:clear()
        render_ch:push({ mode = "draw", cmds = cmds })
        if err_ch then
            local rerr, has_err = err_ch:tryPop()
            if has_err and rerr and rerr ~= "" then
                return true, tostring(rerr)
            end
        end
        return true, nil
    else
        local ok, err = hud.DrawCanvas(cmds, 0)
        return ok, err
    end
end

-- ==================== 主采集循环 ====================
print(string.format(
    "[UIMirror] 极速双线程穿透镜像已启动 | 屏幕=%dx%d dpi=%d | 帧预算=%dms | 异步渲染=%s | 顶部停止按钮=(%d,%d %dx%d) | 过滤包名=%s",
    sw, sh, dpi or 0, REFRESH_MS, tostring(use_async_render), stop_x, stop_y, stop_w, stop_h, tostring(ONLY_PKG or "全部应用")
))

local last_fp = ""
local frame_cnt = 0
local tick_cnt = 0
local empty_ticks = 0
local hot_ticks = 30 -- 活跃突发窗口：界面刚变化时零等待高频采样，静止后自动微降巡检功耗
local log_last_ms = {}

local function log_throttled(key, msg)
    local t = now_ms()
    local prev = log_last_ms[key]
    if not prev or (t - prev) >= 3000.0 then
        log_last_ms[key] = t
        print(msg)
    end
end

local has_fast_snapshot = (type(uiacc.Snapshot) == "function")

while running do
    local t_start = now_ms()
    tick_cnt = tick_cnt + 1
    if tick_cnt % 40 == 1 then
        refresh_display_metrics()
    end

    local ok, nodes, snap_err
    if has_fast_snapshot then
        ok, nodes, snap_err = pcall(uiacc.Snapshot, 0)
    else
        ok, nodes, snap_err = pcall(function() return uiacc.New(0):Find() end)
    end

    pump_stop_events()
    if not running then break end

    if not ok then
        log_throttled("snap_exc", "[UIMirror] 节点抓取异常: " .. tostring(nodes))
    elseif type(nodes) ~= "table" then
        log_throttled("snap_err", "[UIMirror] 节点服务错误: " .. tostring(snap_err or "UiAutomation 返回空")
            .. "（请检查是否被其他无障碍/uiautomator进程占用，或开启 USB 调试安全设置）")
    else
        local cmds, pkg, cnt, fp = build_scene(nodes, last_fp)
        if cmds == "UNCHANGED" then
            if hot_ticks > 0 then
                hot_ticks = hot_ticks - 1
            end
        elseif cmds == nil or #cmds == 0 then
            empty_ticks = empty_ticks + 1
            if fp ~= last_fp then
                last_fp = fp
                submit_clear()
            end
            if frame_cnt == 0 and empty_ticks >= 20 then
                log_throttled("empty_nodes", string.format(
                    "[UIMirror] 暂未捕获可绘制节点 | raw=%d | 状态=%s",
                    #nodes, tostring(fp)
                ))
            end
        else
            empty_ticks = 0
            hot_ticks = 30
            last_fp = fp
            local draw_ok, draw_warn = submit_draw(cmds)
            if draw_warn then
                log_throttled("draw_err", "[UIMirror] 原生浮窗绘制警告: " .. tostring(draw_warn))
            end
            if draw_ok then
                frame_cnt = frame_cnt + 1
                if frame_cnt == 1 or (frame_cnt % 25 == 0) then
                    local snap_cost = now_ms() - t_start
                    print(string.format("[UIMirror] 极速刷新 #%d | pkg=%s | nodes=%d | drawCmds=%d | 单帧耗时=%.1fms",
                        frame_cnt, pkg ~= "" and pkg or "(unknown)", cnt, #cmds, snap_cost))
                end
            end
        end
    end

    pump_stop_events()
    if not running then break end

    -- 帧预算节拍：sleep 内部会自动泵发顶部停止按钮的点击回调，零轮询延迟
    local elapsed = now_ms() - t_start
    local budget = (hot_ticks > 0) and REFRESH_MS or math.max(REFRESH_MS, 32)
    local remain = math.floor(budget - elapsed)
    if remain > 1 then
        sleep(remain)
    else
        sleep(1)
    end
end

stop_mirror("透视循环结束")
