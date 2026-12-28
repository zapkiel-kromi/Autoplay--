-- ============================================================================
-- AutoPlay 极简通用 Lua 代理层 (唯一后端: libautoplay.so)
-- 所有 15 个模块业务、XML .ui 布局引擎、句柄池均在 libautoplay.so 内部完成，
-- 本文件仅通过 ap_invoke / ap_invoke_obj / ap_release_handle 做动态转发与本地回调派发。
-- 未来接入 Python / JS 等其他语言，仅需照此实现几十行薄代理即可复用全部能力。
-- ============================================================================
local ffi = require("ffi")
local bit = require("bit")

ffi.cdef[[
int ap_core_is_initialized(void);
void ap_core_set_runtime_dir(const char* dir);
int ap_core_init(const char* dex_path, const char* uihost_apk_path);
const char* ap_core_last_error(void);
int64_t ap_core_now_ms(void);
void ap_core_sleep(int64_t ms);
void ap_core_free(void* p);

int ap_invoke(const char* module, const char* method, const char* args_json,
              char** out_json, size_t* out_len);
int ap_invoke_obj(const char* kind, int64_t handle_id, const char* method,
                  const char* args_json, char** out_json, size_t* out_len);
void ap_release_handle(const char* kind, int64_t handle_id);
const char* ap_list_api_json(void);

char* ap_utils_base64_encode(const uint8_t* data, size_t len, size_t* out_len);
uint8_t* ap_utils_base64_decode(const char* b64, size_t len, size_t* out_len);
]]

-- 1. 加载统一后端 libautoplay.so
local function load_core_so()
    if type(_G.__AUTOPLAY_CORE_MOCK) == "table" then return _G.__AUTOPLAY_CORE_MOCK end
    local rt = os.getenv("AUTOPLAY_RUNTIME_DIR") or "/data/local/tmp/autoplay"
    local cands = {}
    if type(_G.__AUTOPLAY_SO_PATH) == "string" and _G.__AUTOPLAY_SO_PATH ~= "" then
        cands[#cands + 1] = _G.__AUTOPLAY_SO_PATH
    end
    cands[#cands + 1] = rt .. "/libautoplay.so"
    cands[#cands + 1] = "./libautoplay.so"
    cands[#cands + 1] = "/data/local/tmp/libautoplay.so"
    cands[#cands + 1] = "libautoplay.so"
    local last_err = ""
    for i = 1, #cands do
        local ok, lib = pcall(ffi.load, cands[i])
        if ok and lib then return lib end
        last_err = tostring(lib)
    end
    error("加载统一后端 libautoplay.so 失败: " .. last_err)
end

local C = load_core_so()
if C.ap_core_is_initialized() == 0 then
    local rt = os.getenv("AUTOPLAY_RUNTIME_DIR")
    if rt and rt ~= "" then C.ap_core_set_runtime_dir(rt) end
    if C.ap_core_init(nil, nil) == 0 then
        error("libautoplay.so 初始化失败: " .. ffi.string(C.ap_core_last_error()))
    end
end

-- 2. 轻量 JSON 编解码（支持 UTF-8/代理对、nil 保序、二进制 $b64 与对象句柄 $h）
local JSON_NULL = {}
local ESC_MAP = { ['"'] = '\\"', ['\\'] = '\\\\', ['\b'] = '\\b', ['\f'] = '\\f', ['\n'] = '\\n', ['\r'] = '\\r', ['\t'] = '\\t' }

local function is_valid_utf8_no_nul(s)
    local i, n = 1, #s
    while i <= n do
        local b = string.byte(s, i)
        if b == 0 then return false
        elseif b < 0x80 then i = i + 1
        elseif b >= 0xC2 and b <= 0xDF then
            local b2 = string.byte(s, i + 1)
            if not b2 or b2 < 0x80 or b2 > 0xBF then return false end
            i = i + 2
        elseif b >= 0xE0 and b <= 0xEF then
            local b2, b3 = string.byte(s, i + 1, i + 2)
            if not b2 or not b3 or b2 < 0x80 or b2 > 0xBF or b3 < 0x80 or b3 > 0xBF then return false end
            if (b == 0xE0 and b2 < 0xA0) or (b == 0xED and b2 >= 0xA0) then return false end
            i = i + 3
        elseif b >= 0xF0 and b <= 0xF4 then
            local b2, b3, b4 = string.byte(s, i + 1, i + 3)
            if not b2 or not b3 or not b4 or b2 < 0x80 or b2 > 0xBF or b3 < 0x80 or b3 > 0xBF or b4 < 0x80 or b4 > 0xBF then return false end
            if (b == 0xF0 and b2 < 0x90) or (b == 0xF4 and b2 > 0x8F) then return false end
            i = i + 4
        else return false end
    end
    return true
end

local function b64_encode(s)
    if #s == 0 then return "" end
    local outLen = ffi.new("size_t[1]")
    local p = C.ap_utils_base64_encode(ffi.cast("const uint8_t*", s), #s, outLen)
    if p == nil then return "" end
    local res = ffi.string(p, tonumber(outLen[0]))
    C.ap_core_free(p)
    return res
end

local function b64_decode(s)
    if #s == 0 then return "" end
    local outLen = ffi.new("size_t[1]")
    local p = C.ap_utils_base64_decode(s, #s, outLen)
    if p == nil then return "" end
    local res = ffi.string(p, tonumber(outLen[0]))
    C.ap_core_free(p)
    return res
end

local function encode_str(s, binary_safe)
    if binary_safe and not is_valid_utf8_no_nul(s) then
        return '{"$b64":"' .. b64_encode(s) .. '"}'
    end
    return '"' .. s:gsub('[%z\1-\31"\\]', function(c)
        return ESC_MAP[c] or string.format('\\u%04x', string.byte(c))
    end) .. '"'
end

local function encode_val(v, binary_safe)
    local t = type(v)
    if v == nil or v == JSON_NULL then return "null"
    elseif t == "boolean" then return v and "true" or "false"
    elseif t == "number" then
        if v ~= v or v == math.huge or v == -math.huge then return "0" end
        return tostring(v)
    elseif t == "string" then return encode_str(v, binary_safe)
    elseif t == "table" then
        local hk = rawget(v, "_hkind")
        if hk then
            return '{"$h":"' .. hk .. '","id":' .. tostring(rawget(v, "_hid") or 0) .. '}'
        end
        local max_i, count, is_arr = 0, 0, true
        for k in pairs(v) do
            count = count + 1
            if type(k) ~= "number" or k < 1 or k ~= math.floor(k) then is_arr = false
            elseif k > max_i then max_i = k end
        end
        if count == 0 then return "{}" end
        if is_arr and max_i == count then
            local parts = {}
            for i = 1, max_i do parts[i] = encode_val(v[i], binary_safe) end
            return "[" .. table.concat(parts, ",") .. "]"
        end
        local parts = {}
        for k, val in pairs(v) do
            parts[#parts + 1] = encode_str(tostring(k), false) .. ":" .. encode_val(val, binary_safe)
        end
        return "{" .. table.concat(parts, ",") .. "}"
    end
    return encode_str(tostring(v), false)
end

local function encode_args(argc, ...)
    if argc == 0 then return "[]" end
    local parts = {}
    for i = 1, argc do parts[i] = encode_val(select(i, ...), true) end
    return "[" .. table.concat(parts, ",") .. "]"
end

local function cp_to_utf8(cp)
    local band, rshift, bor = bit.band, bit.rshift, bit.bor
    if cp <= 0x7F then return string.char(cp)
    elseif cp <= 0x7FF then return string.char(bor(0xC0, rshift(cp, 6)), bor(0x80, band(cp, 0x3F)))
    elseif cp <= 0xFFFF then return string.char(bor(0xE0, rshift(cp, 12)), bor(0x80, band(rshift(cp, 6), 0x3F)), bor(0x80, band(cp, 0x3F)))
    else return string.char(bor(0xF0, rshift(cp, 18)), bor(0x80, band(rshift(cp, 12), 0x3F)), bor(0x80, band(rshift(cp, 6), 0x3F)), bor(0x80, band(cp, 0x3F))) end
end

local function decode_raw(str)
    if type(str) ~= "string" then return nil end
    local pos, len = 1, #str
    local function skip() pos = str:match("^%s*()", pos) or (len + 1) end
    local parse_val
    local function parse_str()
        pos = pos + 1
        local out, start = {}, pos
        while pos <= len do
            local b = string.byte(str, pos)
            if b == 34 then
                if pos > start then out[#out + 1] = str:sub(start, pos - 1) end
                pos = pos + 1
                return table.concat(out)
            elseif b == 92 then
                if pos > start then out[#out + 1] = str:sub(start, pos - 1) end
                local esc = str:sub(pos + 1, pos + 1)
                if esc == "u" then
                    local h1 = tonumber(str:sub(pos + 2, pos + 5), 16) or 0
                    pos = pos + 6
                    if h1 >= 0xD800 and h1 <= 0xDBFF and str:sub(pos, pos + 1) == "\\u" then
                        local h2 = tonumber(str:sub(pos + 2, pos + 5), 16) or 0
                        if h2 >= 0xDC00 and h2 <= 0xDFFF then
                            pos = pos + 6
                            h1 = 0x10000 + bit.lshift(h1 - 0xD800, 10) + (h2 - 0xDC00)
                        end
                    end
                    out[#out + 1] = cp_to_utf8(h1)
                else
                    local m = { ['"'] = '"', ['\\'] = '\\', ['/'] = '/', b = '\b', f = '\f', n = '\n', r = '\r', t = '\t' }
                    out[#out + 1] = m[esc] or esc
                    pos = pos + 2
                end
                start = pos
            else pos = pos + 1 end
        end
        return table.concat(out)
    end
    parse_val = function()
        skip()
        if pos > len then return JSON_NULL end
        local c = string.byte(str, pos)
        if c == 34 then return parse_str()
        elseif c == 123 then
            pos = pos + 1; local obj = {}; skip()
            if string.byte(str, pos) == 125 then pos = pos + 1; return obj end
            while pos <= len do
                skip()
                local k = parse_str()
                skip(); if string.byte(str, pos) == 58 then pos = pos + 1 end
                obj[k] = parse_val()
                skip()
                local sep = string.byte(str, pos)
                if sep == 44 then pos = pos + 1 elseif sep == 125 then pos = pos + 1; break else break end
            end
            return obj
        elseif c == 91 then
            pos = pos + 1; local arr = {}; skip()
            if string.byte(str, pos) == 93 then pos = pos + 1; return arr end
            while pos <= len do
                arr[#arr + 1] = parse_val()
                skip()
                local sep = string.byte(str, pos)
                if sep == 44 then pos = pos + 1 elseif sep == 93 then pos = pos + 1; break else break end
            end
            return arr
        elseif str:sub(pos, pos + 3) == "true" then pos = pos + 4; return true
        elseif str:sub(pos, pos + 4) == "false" then pos = pos + 5; return false
        elseif str:sub(pos, pos + 3) == "null" then pos = pos + 4; return JSON_NULL
        else
            local s = str:match("^-?%d+%.?%d*[eE]?[+-]?%d*", pos)
            if s and #s > 0 then pos = pos + #s; return tonumber(s) end
            return JSON_NULL
        end
    end
    return parse_val()
end

-- 3. 统一句柄池代理 & 回调表（本地仅保存 Lua 闭包）
local handle_cache = setmetatable({}, { __mode = "v" })
local layout_handles, click_cbs, change_cbs, close_cbs, back_cbs = {}, {}, {}, {}, {}
local vdisp_cbs = {}
local image_frame_cb = nil
local IMAGE_PROPS = { width = true, Width = true, height = true, Height = true, stride = true, Stride = true, displayId = true, frameSeq = true, ptr = true }
local CHANGE_TYPES = { checkbox = true, edittext = true, radiogroup = true, spinner = true, tabview = true, tableview = true }

local invoke, invoke_obj, wrap_handle

local function post_decode(v)
    if v == JSON_NULL then return nil end
    if type(v) ~= "table" then return v end
    if type(v["$b64"]) == "string" then return b64_decode(v["$b64"]) end
    if type(v["$h"]) == "string" and type(v.id) == "number" then return wrap_handle(v) end
    local out = {}
    for k, val in pairs(v) do
        local dv = post_decode(val)
        if dv ~= nil then out[k] = dv end
    end
    return out
end

local function unpack_ret(raw_json)
    local resp = decode_raw(raw_json)
    if type(resp) ~= "table" then return nil end
    if resp.ok == false then error(tostring(resp.err or "libautoplay 调用失败"), 3) end
    local r = resp.r
    if type(r) ~= "table" then return end
    local n = #r
    if n == 0 then return end
    local out = {}
    for i = 1, n do out[i] = post_decode(r[i]) end
    return unpack(out, 1, n)
end

local out_ptr = ffi.new("char*[1]")
local out_len = ffi.new("size_t[1]")

invoke = function(mod, method, argc, ...)
    local args_json = encode_args(argc, ...)
    C.ap_invoke(mod, method, args_json, out_ptr, out_len)
    if out_ptr[0] == nil then return nil end
    local s = ffi.string(out_ptr[0], tonumber(out_len[0]))
    C.ap_core_free(out_ptr[0])
    out_ptr[0] = nil
    return unpack_ret(s)
end

invoke_obj = function(kind, id, method, argc, ...)
    local args_json = encode_args(argc, ...)
    C.ap_invoke_obj(kind, id, method, args_json, out_ptr, out_len)
    if out_ptr[0] == nil then return nil end
    local s = ffi.string(out_ptr[0], tonumber(out_len[0]))
    C.ap_core_free(out_ptr[0])
    out_ptr[0] = nil
    return unpack_ret(s)
end

local function cleanup_layout_cbs(handle)
    local nm = rawget(handle, "_name")
    local wmap = rawget(handle, "_widgets")
    if wmap then for wid in pairs(wmap) do click_cbs[wid] = nil; change_cbs[wid] = nil end end
    if nm then close_cbs[nm] = nil; back_cbs[nm] = nil; layout_handles[nm] = nil end
end

local HandleMT = {
    __index = function(self, key)
        local kind, id = rawget(self, "_hkind"), rawget(self, "_hid")
        if kind == "image" then
            if IMAGE_PROPS[key] then
                local val = invoke_obj("image", id, "$prop", 1, key)
                return (key == "ptr" and val) and ffi.cast("void*", val) or val
            elseif key == "GetLightUserData" then
                return function()
                    local p, w, h, st = invoke_obj("image", id, "GetLightUserData", 0)
                    return p and ffi.cast("void*", p) or nil, w, h, st
                end
            elseif key == "Release" then
                return function()
                    local g = rawget(self, "_gc")
                    if g then ffi.gc(g, nil); rawset(self, "_gc", nil) end
                    C.ap_release_handle("image", id)
                end
            end
        elseif kind == "uilayout" then
            if key == "onClick" then
                return function(s, wid, fn)
                    if s ~= self then wid, fn = s, wid end
                    local w = tostring(wid or "")
                    if w ~= "" then click_cbs[w] = fn; local wm = rawget(self, "_widgets"); if wm then wm[w] = wm[w] or "custom" end end
                    return self
                end
            elseif key == "onChange" then
                return function(s, wid, fn)
                    if s ~= self then wid, fn = s, wid end
                    local w = tostring(wid or "")
                    if w ~= "" then change_cbs[w] = fn; local wm = rawget(self, "_widgets"); if wm then wm[w] = wm[w] or "custom" end end
                    return self
                end
            elseif key == "onClose" then
                return function(s, fn) if s ~= self then fn = s end; close_cbs[rawget(self, "_name")] = fn; return self end
            elseif key == "onBack" then
                return function(s, fn)
                    if s ~= self then fn = s end
                    local nm = rawget(self, "_name"); back_cbs[nm] = fn
                    invoke("ui", "setBackEnabled", 2, nm, fn ~= nil)
                    return self
                end
            elseif key == "bind" then
                return function(s, handlers)
                    if s ~= self then handlers = s end
                    if type(handlers) ~= "table" then return self end
                    local wm = rawget(self, "_widgets") or {}
                    for k, v in pairs(handlers) do
                        local kk = tostring(k)
                        if kk == "onClose" or kk == "close" then self:onClose(v)
                        elseif kk == "onBack" or kk == "onBackEvent" or kk == "back" then self:onBack(v)
                        elseif type(v) == "table" then
                            if v.onClick ~= nil then self:onClick(kk, v.onClick) end
                            if v.onChange ~= nil then self:onChange(kk, v.onChange) end
                        elseif wm[kk] and CHANGE_TYPES[wm[kk]] then self:onChange(kk, v)
                        else self:onClick(kk, v) end
                    end
                    return self
                end
            elseif key == "destroy" or key == "dismiss" or key == "close" then
                return function() cleanup_layout_cbs(self); return invoke_obj("uilayout", id, "destroy", 0) end
            end
        elseif kind == "vdisplay" then
            if key == "SetTouchCallback" then
                return function(s, cb)
                    if s ~= self then cb = s end
                    if cb ~= nil and type(cb) ~= "function" then error("SetTouchCallback 需要传入 function 或 nil") end
                    local did = rawget(self, "_did") or invoke_obj("vdisplay", id, "GetDisplayId", 0)
                    rawset(self, "_did", did)
                    vdisp_cbs[did] = cb
                    return invoke_obj("vdisplay", id, "SetTouchCallbackEnabled", 1, cb ~= nil)
                end
            elseif key == "Destroy" then
                return function()
                    local did = rawget(self, "_did") or invoke_obj("vdisplay", id, "GetDisplayId", 0)
                    vdisp_cbs[did] = nil
                    return invoke_obj("vdisplay", id, "Destroy", 0)
                end
            end
        end
        return function(...)
            local n = select("#", ...)
            if n >= 1 and select(1, ...) == self then
                return invoke_obj(kind, id, key, n - 1, select(2, ...))
            end
            return invoke_obj(kind, id, key, n, ...)
        end
    end,
    __tostring = function(self)
        local kind, id = rawget(self, "_hkind"), rawget(self, "_hid")
        if kind == "uiobj" then return self:ToString() end
        if kind == "image" then return string.format("Image(%dx%d)", self.Width or 0, self.Height or 0) end
        return string.format("AutoPlay<%s#%d>", kind, id)
    end,
}

wrap_handle = function(raw)
    local kind, id = raw["$h"], raw.id
    local ck = kind .. ":" .. tostring(id)
    local existing = handle_cache[ck]
    if existing then return existing end
    local obj = {
        _hkind = kind,
        _hid = id,
        _gc = ffi.gc(ffi.new("int[1]"), function() C.ap_release_handle(kind, id) end),
    }
    if kind == "uilayout" then
        local nm = raw["$name"]
        obj._name = nm
        obj._widgets = post_decode(raw["$widgets"]) or {}
        if nm then layout_handles[nm] = obj end
        local inl = raw["$inline"]
        if type(inl) == "table" then
            if type(inl.clicks) == "table" then for k, v in pairs(inl.clicks) do click_cbs[k] = v end end
            if type(inl.changes) == "table" then for k, v in pairs(inl.changes) do change_cbs[k] = v end end
            if type(inl.onClose) == "string" and nm then close_cbs[nm] = inl.onClose end
            if type(inl.onBack) == "string" and nm then back_cbs[nm] = inl.onBack end
        end
    end
    setmetatable(obj, HandleMT)
    handle_cache[ck] = obj
    return obj
end

-- 4. 动态注册全部 15 个全局模块（零硬编码接口表，完全由 libautoplay.so 驱动）
local function make_module_proxy(mod_name)
    return setmetatable({}, {
        __index = function(tbl, key)
            local fn = function(...) return invoke(mod_name, key, select("#", ...), ...) end
            rawset(tbl, key, fn)
            return fn
        end,
    })
end

local modules = {}
local api_list = post_decode(decode_raw(ffi.string(C.ap_list_api_json()))) or {}
for i = 1, #api_list do
    local name = api_list[i]
    local proxy = make_module_proxy(name)
    modules[name] = proxy
    _G[name] = proxy
    package.loaded["autoplay." .. name] = proxy
end

-- 预热 motion.KEYCODE_* 与 device.* 静态常量（只读一次，零后续 RPC）
for _, cname in ipairs({ "motion", "device" }) do
    local ok, consts = pcall(invoke, cname, "$constants", 0)
    if ok and type(consts) == "table" then
        for k, v in pairs(consts) do rawset(modules[cname], k, v) end
    end
end

-- 5. 本地 Lua 闭包回调桥接（UI / VDisplay / Images / Alert / sleep 事件泵）
local function run_lua_cb(cb, ev, handle)
    if type(cb) == "function" then
        local ok, err = pcall(cb, ev and ev.value, ev, handle)
        if not ok then io.stderr:write("[UI] 回调执行异常: " .. tostring(err) .. "\n") end
    elseif type(cb) == "string" and cb ~= "" then
        local t = cb:match("^%s*(.-)%s*$")
        if t:match("^[%a_][%w_]*$") and type(_G[t]) == "function" then
            local ok, err = pcall(_G[t], ev and ev.value, ev, handle)
            if not ok then io.stderr:write("[UI] 回调执行异常 (" .. t .. "): " .. tostring(err) .. "\n") end
        else
            local fn, cerr = loadstring(cb)
            if not fn then io.stderr:write("[UI] 回调语法错误: " .. tostring(cerr) .. "\n"); return end
            local ok, err = pcall(fn)
            if not ok then io.stderr:write("[UI] 回调运行异常: " .. tostring(err) .. "\n") end
        end
    end
end

local ui, vdisplay, images, utils = modules.ui, modules.vdisplay, modules.images, modules.utils

function images.SetCallback(fn)
    if fn ~= nil and type(fn) ~= "function" then error("images.SetCallback 须传入 function 或 nil") end
    image_frame_cb = fn
    return invoke("images", "SetCallbackEnabled", 1, fn ~= nil)
end
function images.PollCallback()
    if type(image_frame_cb) ~= "function" then return 0 end
    local cnt = 0
    while true do
        local img, did = invoke("images", "PollCallbackFrame", 0)
        if not img then break end
        cnt = cnt + 1
        local ok, err = pcall(image_frame_cb, img, did or 0)
        if not ok then io.stderr:write("[images] SetCallback 回调异常: " .. tostring(err) .. "\n") end
    end
    return cnt
end

function vdisplay.PollEvents(timeoutMs)
    local events = invoke("vdisplay", "PollTouchRaw", 1, tonumber(timeoutMs) or 0)
    if type(events) ~= "table" then return 0 end
    for i = 1, #events do
        local ev = events[i]
        local cb = type(ev) == "table" and vdisp_cbs[ev.displayId] or nil
        if cb then
            local ok, err = pcall(cb, ev.x or 0, ev.y or 0, ev.action or 0, ev.displayId or 0)
            if not ok then io.stderr:write("[vdisplay] SetTouchCallback 回调异常: " .. tostring(err) .. "\n") end
        end
    end
    return #events
end
function vdisplay.DestroyAll() vdisp_cbs = {}; return invoke("vdisplay", "DestroyAll", 0) end

function ui.setOnClick(name, ev) local n = tostring(name or ""); if n == "" then return false end; click_cbs[n] = ev; return true end
function ui.setOnChange(name, ev) local n = tostring(name or ""); if n == "" then return false end; change_cbs[n] = ev; return true end
function ui.setOnClose(name, ev) local n = tostring(name or ""); if n == "" then return false end; close_cbs[n] = ev; return true end
function ui.setOnBackEvent(name, ev)
    local n = tostring(name or ""); if n == "" then return false end
    back_cbs[n] = ev; return invoke("ui", "setBackEnabled", 2, n, ev ~= nil)
end
function ui.destroy(target)
    if type(target) == "table" and rawget(target, "_hkind") == "uilayout" then cleanup_layout_cbs(target) end
    return invoke("ui", "destroy", 1, target)
end
function ui.pollEvents(timeoutMs)
    local events = invoke("ui", "pollEventsRaw", 1, tonumber(timeoutMs) or 0)
    local cnt = 0
    if type(events) == "table" then
        for i = 1, #events do
            local ev = events[i]
            if type(ev) == "table" then
                local tp, id, wid = ev.type, ev.id, ev.winId
                local h = (wid and layout_handles[wid]) or (id and layout_handles[id]) or nil
                if tp == "click" and click_cbs[id] then run_lua_cb(click_cbs[id], ev, h)
                elseif tp == "change" and change_cbs[id] then run_lua_cb(change_cbs[id], ev, h)
                elseif tp == "close" then
                    if wid then invoke("ui", "markClosed", 1, wid) end
                    if id then invoke("ui", "markClosed", 1, id) end
                    local cb = close_cbs[id] or close_cbs[wid]
                    if cb then run_lua_cb(cb, ev, h) end
                elseif tp == "back" then
                    local cb = back_cbs[id] or back_cbs[wid]
                    if cb then run_lua_cb(cb, ev, h) end
                elseif tp == "callLua" then run_lua_cb(ev.value or ev.text, ev, h) end
            end
        end
        cnt = #events
    end
    return cnt + vdisplay.PollEvents(0) + images.PollCallback()
end
ui.PollEvents = ui.pollEvents
function ui.closeAll()
    layout_handles, click_cbs, change_cbs, close_cbs, back_cbs = {}, {}, {}, {}, {}
    return invoke("ui", "closeAll", 0)
end
ui.CloseAll = ui.closeAll

local alert_seq = 0
function utils.Alert(title, content, btn1, btn2)
    local b1, b2 = tostring(btn1 or ""), tostring(btn2 or "")
    if b1 == "" and b2 == "" then b2 = "确定" end
    alert_seq = alert_seq + 1
    local lid, res, closed = "__ap_alert_" .. alert_seq, 0, false
    ui.beginUiQueue(); ui.newLayout(lid, -2, -2); ui.setTitleText(lid, tostring(title or "提示"))
    if tostring(content or "") ~= "" then ui.addTextView(lid, lid .. "_msg", tostring(content)); ui.newRow(lid, lid .. "_rb") end
    if b1 ~= "" then ui.addButton(lid, lid .. "_b1", b1); ui.setOnClick(lid .. "_b1", function() res = 0; closed = true; ui.dismiss(lid) end) end
    if b2 ~= "" then ui.addButton(lid, lid .. "_b2", b2); ui.setBackground(lid .. "_b2", "#FF2F80ED"); ui.setOnClick(lid .. "_b2", function() res = 1; closed = true; ui.dismiss(lid) end) end
    ui.setOnClose(lid, function() closed = true end); ui.show(lid, false); ui.endUiQueue()
    while not closed do ui.pollEvents(50) end
    return res
end

function utils.InputAlert(title, content, placeholder, defaultText, btn1, btn2)
    local b1, b2 = tostring(btn1 or ""), tostring(btn2 or "")
    if b1 == "" and b2 == "" then b2 = "确定" end
    alert_seq = alert_seq + 1
    local lid, confirmed, closed, val = "__ap_input_" .. alert_seq, false, false, tostring(defaultText or "")
    local et = lid .. "_et"
    ui.beginUiQueue(); ui.newLayout(lid, -2, -2); ui.setTitleText(lid, tostring(title or "输入"))
    if tostring(content or "") ~= "" then ui.addTextView(lid, lid .. "_msg", tostring(content)); ui.newRow(lid, lid .. "_ret") end
    ui.addEditText(lid, et, val, -1, -2)
    if placeholder and tostring(placeholder) ~= "" then ui.setEditHintText(et, tostring(placeholder)) end
    ui.newRow(lid, lid .. "_rb")
    if b1 ~= "" and b2 ~= "" then
        ui.addButton(lid, lid .. "_b1", b1); ui.setOnClick(lid .. "_b1", function() closed = true; ui.dismiss(lid) end)
        ui.addButton(lid, lid .. "_b2", b2); ui.setBackground(lid .. "_b2", "#FF2F80ED")
        ui.setOnClick(lid .. "_b2", function() val = ui.getValue(et); confirmed = true; closed = true; ui.dismiss(lid) end)
    else
        ui.addButton(lid, lid .. "_b1", b2 ~= "" and b2 or b1); ui.setBackground(lid .. "_b1", "#FF2F80ED")
        ui.setOnClick(lid .. "_b1", function() val = ui.getValue(et); confirmed = true; closed = true; ui.dismiss(lid) end)
    end
    ui.setOnClose(lid, function() closed = true end); ui.show(lid, false); ui.endUiQueue()
    while not closed do ui.pollEvents(50) end
    if confirmed then return val, true end
    return "", false
end

local function raw_sleep(ms)
    if type(_G.__autoplay_thread_sleep) == "function" then _G.__autoplay_thread_sleep(ms) else C.ap_core_sleep(ms) end
end
function _G.sleep(ms)
    local t = math.floor(tonumber(ms) or 0)
    if t <= 0 then
        if invoke("ui", "hasActiveLayouts", 0) then ui.pollEvents(0) end
        return
    end
    if not invoke("ui", "hasActiveLayouts", 0) then raw_sleep(t); return end
    local deadline = tonumber(C.ap_core_now_ms()) + t
    local polled_once = false
    while true do
        local rem = deadline - tonumber(C.ap_core_now_ms())
        if polled_once and rem <= 0 then break end
        if invoke("ui", "hasActiveLayouts", 0) then
            local wait_ms = rem > 0 and (rem < 45 and rem or 45) or 0
            ui.pollEvents(wait_ms)
            polled_once = true
            if rem <= 0 then break end
        else
            if rem > 0 then raw_sleep(rem) end
            break
        end
    end
end
function utils.Sleep(ms) _G.sleep(ms) end

-- 导出 jsonLib 与 autoplay 聚合表
local jsonLib = {
    encode = function(v) return encode_val(v, false) end,
    decode = function(s) return post_decode(decode_raw(s)) end,
}
_G.jsonLib = jsonLib
package.loaded["autoplay.json"] = jsonLib
modules.json = jsonLib
package.loaded["autoplay"] = modules
return modules
