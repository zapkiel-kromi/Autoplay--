#include "lua_thread.h"

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstring>
#include <deque>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <unordered_map>
#include <utility>
#include <vector>

namespace {

constexpr const char* kThreadMt = "AutoPlay.ThreadHandle";
constexpr const char* kLockMt = "AutoPlay.ThreadLock";
constexpr const char* kChannelMt = "AutoPlay.ThreadChannel";
constexpr const char* kInterruptSentinel = "__AUTOPLAY_THREAD_INTERRUPTED__";
constexpr int kMaxSerializeDepth = 32;

struct SharedLock {
    std::recursive_timed_mutex mu;
};

struct SharedChannel;

struct SharedValue {
    enum class Kind {
        Nil,
        Bool,
        Number,
        String,
        Table,
        FunctionBytecode,
        Lock,
        Channel
    };

    Kind kind = Kind::Nil;
    bool boolVal = false;
    double numVal = 0.0;
    std::string strVal;
    std::vector<std::pair<SharedValue, SharedValue>> tableEntries;
    std::shared_ptr<SharedLock> lockPtr;
    std::shared_ptr<SharedChannel> chanPtr;
};

struct SharedChannel {
    std::mutex mu;
    std::condition_variable cvNotEmpty;
    std::condition_variable cvNotFull;
    std::deque<SharedValue> queue;
    size_t capacity = 0; // 0 = 无界
    bool closed = false;
};

struct ThreadSlot {
    int64_t id = 0;
    std::atomic<bool> interrupted{false};
    std::atomic<bool> finished{false};
    std::atomic<bool> succeeded{true};

    std::mutex stateMu;
    std::condition_variable wakeCv;
    std::condition_variable doneCv;
    std::string errorMsg;
    std::vector<SharedValue> returnValues;

    std::mutex joinMu;
    std::thread worker;
    bool joined = false;

    void requestInterrupt() {
        interrupted.store(true, std::memory_order_release);
        wakeCv.notify_all();
    }

    void joinWorker() {
        std::lock_guard<std::mutex> lk(joinMu);
        if (!joined && worker.joinable()) {
            if (worker.get_id() != std::this_thread::get_id()) {
                worker.join();
                joined = true;
            }
        }
    }

    bool joinWorkerWithTimeout(int timeoutMs) {
        {
            std::unique_lock<std::mutex> lk(stateMu);
            if (!finished.load(std::memory_order_acquire)) {
                if (timeoutMs < 0) {
                    doneCv.wait(lk, [&]() { return finished.load(std::memory_order_acquire); });
                } else {
                    doneCv.wait_for(lk, std::chrono::milliseconds(timeoutMs),
                                    [&]() { return finished.load(std::memory_order_acquire); });
                }
            }
        }
        if (!finished.load(std::memory_order_acquire)) {
            return false;
        }
        joinWorker();
        return true;
    }

    void detachIfJoinable() {
        std::lock_guard<std::mutex> lk(joinMu);
        if (!joined && worker.joinable()) {
            worker.detach();
            joined = true;
        }
    }

    ~ThreadSlot() {
        requestInterrupt();
        if (!joinWorkerWithTimeout(300)) {
            detachIfJoinable();
        }
    }
};

struct LuaThreadUd {
    std::shared_ptr<ThreadSlot> slot;
};

struct LuaLockUd {
    std::shared_ptr<SharedLock> lock;
};

struct LuaChannelUd {
    std::shared_ptr<SharedChannel> ch;
};

// 全局多线程管理器（进程内全部 LuaJIT VM 共享）
struct ThreadRuntime {
    AutoPlayStateInitFn initFn = nullptr;
    std::atomic<int64_t> nextTid{1};
    std::atomic<bool> shuttingDown{false};

    std::mutex threadsMu;
    std::unordered_map<int64_t, std::shared_ptr<ThreadSlot>> activeThreads;

    std::mutex kvMu;
    std::unordered_map<std::string, SharedValue> kvStore;

    std::mutex namedLocksMu;
    std::unordered_map<std::string, std::shared_ptr<SharedLock>> namedLocks;

    std::mutex namedChansMu;
    std::unordered_map<std::string, std::shared_ptr<SharedChannel>> namedChans;
};

ThreadRuntime& rt() {
    static ThreadRuntime instance;
    return instance;
}

thread_local ThreadSlot* t_currentSlot = nullptr;

// ==================== 跨线程值序列化 / 反序列化 ====================

int dumpWriter(lua_State*, const void* p, size_t sz, void* ud) {
    auto* buf = static_cast<std::string*>(ud);
    buf->append(static_cast<const char*>(p), sz);
    return 0;
}

bool dumpLuaFunction(lua_State* L, int idx, std::string& outBytecode, std::string& outErr) {
    if (!lua_isfunction(L, idx) || lua_iscfunction(L, idx)) {
        outErr = "仅支持纯 Lua 函数（不支持 C 函数闭包）";
        return false;
    }
    lua_pushvalue(L, idx);
    std::string buf;
    int rc = lua_dump(L, dumpWriter, &buf);
    lua_pop(L, 1);
    if (rc != 0 || buf.empty()) {
        outErr = "序列化 Lua 函数字节码失败";
        return false;
    }
    outBytecode = std::move(buf);
    return true;
}

int absIndex(lua_State* L, int idx) {
    if (idx > 0 || idx <= LUA_REGISTRYINDEX) return idx;
    return lua_gettop(L) + idx + 1;
}

bool luaToSharedValue(lua_State* L, int idx, SharedValue& out, std::string& outErr, int depth = 0) {
    if (depth > kMaxSerializeDepth) {
        outErr = "跨线程传递的数据表嵌套过深（可能存在循环引用）";
        return false;
    }
    int aidx = absIndex(L, idx);
    int t = lua_type(L, aidx);
    switch (t) {
        case LUA_TNIL:
        case LUA_TNONE:
            out.kind = SharedValue::Kind::Nil;
            return true;
        case LUA_TBOOLEAN:
            out.kind = SharedValue::Kind::Bool;
            out.boolVal = lua_toboolean(L, aidx) != 0;
            return true;
        case LUA_TNUMBER:
            out.kind = SharedValue::Kind::Number;
            out.numVal = static_cast<double>(lua_tonumber(L, aidx));
            return true;
        case LUA_TSTRING: {
            size_t len = 0;
            const char* s = lua_tolstring(L, aidx, &len);
            out.kind = SharedValue::Kind::String;
            out.strVal.assign(s ? s : "", len);
            return true;
        }
        case LUA_TTABLE: {
            out.kind = SharedValue::Kind::Table;
            out.tableEntries.clear();
            lua_pushnil(L);
            while (lua_next(L, aidx) != 0) {
                SharedValue k, v;
                if (!luaToSharedValue(L, -2, k, outErr, depth + 1) ||
                    !luaToSharedValue(L, -1, v, outErr, depth + 1)) {
                    lua_pop(L, 2);
                    return false;
                }
                out.tableEntries.emplace_back(std::move(k), std::move(v));
                lua_pop(L, 1);
            }
            return true;
        }
        case LUA_TFUNCTION: {
            if (lua_iscfunction(L, aidx)) {
                outErr = "无法跨线程传递 C 函数";
                return false;
            }
            if (lua_getupvalue(L, aidx, 1) != nullptr) {
                lua_pop(L, 1);
                outErr = "无法跨线程传递带外层 upvalue 的嵌套函数";
                return false;
            }
            std::string bc;
            if (!dumpLuaFunction(L, aidx, bc, outErr)) {
                return false;
            }
            out.kind = SharedValue::Kind::FunctionBytecode;
            out.strVal = std::move(bc);
            return true;
        }
        case LUA_TUSERDATA: {
            if (void* p = luaL_testudata(L, aidx, kLockMt)) {
                auto* ud = static_cast<LuaLockUd*>(p);
                out.kind = SharedValue::Kind::Lock;
                out.lockPtr = ud->lock;
                return true;
            }
            if (void* p = luaL_testudata(L, aidx, kChannelMt)) {
                auto* ud = static_cast<LuaChannelUd*>(p);
                out.kind = SharedValue::Kind::Channel;
                out.chanPtr = ud->ch;
                return true;
            }
            outErr = "不支持跨线程传递该 userdata 对象（仅支持 Lock / Channel 句柄）";
            return false;
        }
        default:
            outErr = std::string("不支持跨线程传递类型: ") + lua_typename(L, t);
            return false;
    }
}

void pushLockUserdata(lua_State* L, const std::shared_ptr<SharedLock>& lock) {
    void* mem = lua_newuserdata(L, sizeof(LuaLockUd));
    new (mem) LuaLockUd{lock};
    luaL_getmetatable(L, kLockMt);
    lua_setmetatable(L, -2);
}

void pushChannelUserdata(lua_State* L, const std::shared_ptr<SharedChannel>& ch) {
    void* mem = lua_newuserdata(L, sizeof(LuaChannelUd));
    new (mem) LuaChannelUd{ch};
    luaL_getmetatable(L, kChannelMt);
    lua_setmetatable(L, -2);
}

void pushThreadUserdata(lua_State* L, const std::shared_ptr<ThreadSlot>& slot) {
    void* mem = lua_newuserdata(L, sizeof(LuaThreadUd));
    new (mem) LuaThreadUd{slot};
    luaL_getmetatable(L, kThreadMt);
    lua_setmetatable(L, -2);
}

void pushSharedValue(lua_State* L, const SharedValue& val) {
    switch (val.kind) {
        case SharedValue::Kind::Nil:
            lua_pushnil(L);
            break;
        case SharedValue::Kind::Bool:
            lua_pushboolean(L, val.boolVal ? 1 : 0);
            break;
        case SharedValue::Kind::Number:
            lua_pushnumber(L, static_cast<lua_Number>(val.numVal));
            break;
        case SharedValue::Kind::String:
            lua_pushlstring(L, val.strVal.data(), val.strVal.size());
            break;
        case SharedValue::Kind::Table: {
            lua_newtable(L);
            for (const auto& kv : val.tableEntries) {
                pushSharedValue(L, kv.first);
                pushSharedValue(L, kv.second);
                lua_rawset(L, -3);
            }
            break;
        }
        case SharedValue::Kind::FunctionBytecode: {
            if (luaL_loadbuffer(L, val.strVal.data(), val.strVal.size(), "@shared_fn") != LUA_OK) {
                lua_pop(L, 1);
                lua_pushnil(L);
            }
            break;
        }
        case SharedValue::Kind::Lock:
            if (val.lockPtr) {
                pushLockUserdata(L, val.lockPtr);
            } else {
                lua_pushnil(L);
            }
            break;
        case SharedValue::Kind::Channel:
            if (val.chanPtr) {
                pushChannelUserdata(L, val.chanPtr);
            } else {
                lua_pushnil(L);
            }
            break;
    }
}

// ==================== Lua 协同中断钩子 ====================

void threadInterruptHook(lua_State* L, lua_Debug*) {
    if (autoplayThreadIsInterrupted()) {
        luaL_error(L, "%s", kInterruptSentinel);
    }
}

// 后台线程执行主体
struct ThreadLaunchPayload {
    enum class SourceKind {
        Bytecode,
        CodeString,
        FilePath
    };
    SourceKind sourceKind = SourceKind::Bytecode;
    std::string sourceData;
    std::string chunkName;
    std::vector<SharedValue> upvalues;
    std::vector<SharedValue> args;
};

void runWorkerThread(std::shared_ptr<ThreadSlot> slot, ThreadLaunchPayload payload) {
    t_currentSlot = slot.get();

    lua_State* L = luaL_newstate();
    if (!L) {
        {
            std::lock_guard<std::mutex> lk(slot->stateMu);
            slot->errorMsg = "创建子线程 LuaJIT 状态机失败";
        }
        slot->succeeded.store(false, std::memory_order_release);
    } else {
        luaL_openlibs(L);
        if (rt().initFn) {
            rt().initFn(L);
        }

        int loadRc = LUA_OK;
        if (payload.sourceKind == ThreadLaunchPayload::SourceKind::FilePath) {
            loadRc = luaL_loadfile(L, payload.sourceData.c_str());
        } else {
            loadRc = luaL_loadbuffer(
                    L,
                    payload.sourceData.data(),
                    payload.sourceData.size(),
                    payload.chunkName.c_str()
            );
        }

        if (loadRc != LUA_OK) {
            const char* errStr = lua_tostring(L, -1);
            std::string msg = errStr ? errStr : "加载子线程脚本失败";
            std::fprintf(stderr, "[Thread #%lld] 加载失败: %s\n",
                         static_cast<long long>(slot->id), msg.c_str());
            {
                std::lock_guard<std::mutex> lk(slot->stateMu);
                slot->errorMsg = std::move(msg);
            }
            slot->succeeded.store(false, std::memory_order_release);
        } else {
            // 还原外层捕获的 upvalues
            for (size_t i = 0; i < payload.upvalues.size(); ++i) {
                pushSharedValue(L, payload.upvalues[i]);
                if (lua_setupvalue(L, -2, static_cast<int>(i + 1)) == nullptr) {
                    lua_pop(L, 1);
                }
            }

            // 安装轻量指令钩子，保证死循环也可及时响应 t:stop() / thread.stopAll()
            lua_sethook(L, threadInterruptHook, LUA_MASKCOUNT, 2000);

            int baseTop = lua_gettop(L) - 1;
            for (const auto& a : payload.args) {
                pushSharedValue(L, a);
            }
            int callRc = lua_pcall(L, static_cast<int>(payload.args.size()), LUA_MULTRET, 0);
            if (callRc != LUA_OK) {
                const char* errStr = lua_tostring(L, -1);
                std::string msg = errStr ? errStr : "未知 Lua 错误";
                if (msg.find(kInterruptSentinel) != std::string::npos) {
                    // 正常响应中断退出
                    slot->succeeded.store(true, std::memory_order_release);
                } else {
                    std::fprintf(stderr, "[Thread #%lld] 运行时错误: %s\n",
                                 static_cast<long long>(slot->id), msg.c_str());
                    {
                        std::lock_guard<std::mutex> lk(slot->stateMu);
                        slot->errorMsg = std::move(msg);
                    }
                    slot->succeeded.store(false, std::memory_order_release);
                }
            } else {
                int retCount = lua_gettop(L) - baseTop;
                std::vector<SharedValue> rets;
                rets.reserve(retCount > 0 ? static_cast<size_t>(retCount) : 0);
                for (int i = 1; i <= retCount; ++i) {
                    SharedValue sv;
                    std::string serErr;
                    if (!luaToSharedValue(L, baseTop + i, sv, serErr)) {
                        sv.kind = SharedValue::Kind::Nil;
                    }
                    rets.push_back(std::move(sv));
                }
                {
                    std::lock_guard<std::mutex> lk(slot->stateMu);
                    slot->returnValues = std::move(rets);
                }
                slot->succeeded.store(true, std::memory_order_release);
            }
        }
        lua_close(L);
    }

    slot->finished.store(true, std::memory_order_release);
    slot->doneCv.notify_all();
    t_currentSlot = nullptr;

    // 保留已完成线程的句柄由 userdata 持有，活跃映射表中及时移除避免无限增长
    {
        std::lock_guard<std::mutex> lk(rt().threadsMu);
        rt().activeThreads.erase(slot->id);
    }
}

// ==================== Thread 句柄方法 ====================

std::shared_ptr<ThreadSlot> checkThreadSlot(lua_State* L, int idx) {
    auto* ud = static_cast<LuaThreadUd*>(luaL_checkudata(L, idx, kThreadMt));
    if (!ud || !ud->slot) {
        luaL_error(L, "无效的 Thread 句柄");
        return nullptr;
    }
    return ud->slot;
}

int l_threadHandleGc(lua_State* L) {
    auto* ud = static_cast<LuaThreadUd*>(luaL_checkudata(L, 1, kThreadMt));
    if (ud) {
        ud->slot.reset();
    }
    return 0;
}

int l_threadHandleId(lua_State* L) {
    auto slot = checkThreadSlot(L, 1);
    lua_pushinteger(L, static_cast<lua_Integer>(slot->id));
    return 1;
}

int l_threadHandleIsAlive(lua_State* L) {
    auto slot = checkThreadSlot(L, 1);
    lua_pushboolean(L, !slot->finished.load(std::memory_order_acquire));
    return 1;
}

int l_threadHandleInterrupt(lua_State* L) {
    auto slot = checkThreadSlot(L, 1);
    slot->requestInterrupt();
    lua_pushboolean(L, 1);
    return 1;
}

int l_threadHandleJoin(lua_State* L) {
    auto slot = checkThreadSlot(L, 1);
    int timeoutMs = static_cast<int>(luaL_optinteger(L, 2, -1));

    if (t_currentSlot && t_currentSlot->id == slot->id) {
        lua_pushboolean(L, 0);
        lua_pushstring(L, "不能在线程自身内部调用 join()");
        return 2;
    }

    auto waitDone = [&]() -> bool {
        std::unique_lock<std::mutex> lk(slot->stateMu);
        if (timeoutMs < 0) {
            while (!slot->finished.load(std::memory_order_acquire)) {
                if (autoplayThreadIsInterrupted()) return false;
                slot->doneCv.wait_for(lk, std::chrono::milliseconds(25));
            }
            return true;
        }
        auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
        while (!slot->finished.load(std::memory_order_acquire)) {
            if (autoplayThreadIsInterrupted()) return false;
            auto now = std::chrono::steady_clock::now();
            if (now >= deadline) return false;
            auto step = std::min(
                    std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now),
                    std::chrono::milliseconds(25));
            slot->doneCv.wait_for(lk, step.count() > 0 ? step : std::chrono::milliseconds(1));
        }
        return true;
    };

    if (!waitDone()) {
        lua_pushboolean(L, 0);
        lua_pushstring(L, autoplayThreadIsInterrupted() ? "interrupted" : "timeout");
        return 2;
    }

    slot->joinWorker();

    std::lock_guard<std::mutex> lk(slot->stateMu);
    if (!slot->succeeded.load(std::memory_order_acquire)) {
        lua_pushboolean(L, 0);
        lua_pushlstring(L, slot->errorMsg.data(), slot->errorMsg.size());
        return 2;
    }

    lua_pushboolean(L, 1);
    for (const auto& rv : slot->returnValues) {
        pushSharedValue(L, rv);
    }
    return 1 + static_cast<int>(slot->returnValues.size());
}

int l_threadHandleError(lua_State* L) {
    auto slot = checkThreadSlot(L, 1);
    std::lock_guard<std::mutex> lk(slot->stateMu);
    if (slot->errorMsg.empty()) {
        lua_pushnil(L);
    } else {
        lua_pushlstring(L, slot->errorMsg.data(), slot->errorMsg.size());
    }
    return 1;
}

const luaL_Reg kThreadHandleMethods[] = {
    {"id",        l_threadHandleId},
    {"isAlive",   l_threadHandleIsAlive},
    {"interrupt", l_threadHandleInterrupt},
    {"stop",      l_threadHandleInterrupt},
    {"join",      l_threadHandleJoin},
    {"error",     l_threadHandleError},
    {nullptr, nullptr}
};

// ==================== Lock 互斥锁方法 ====================

std::shared_ptr<SharedLock> checkLock(lua_State* L, int idx) {
    auto* ud = static_cast<LuaLockUd*>(luaL_checkudata(L, idx, kLockMt));
    if (!ud || !ud->lock) {
        luaL_error(L, "无效的 Lock 句柄");
        return nullptr;
    }
    return ud->lock;
}

int l_lockGc(lua_State* L) {
    auto* ud = static_cast<LuaLockUd*>(luaL_checkudata(L, 1, kLockMt));
    if (ud) ud->lock.reset();
    return 0;
}

int l_lockAcquire(lua_State* L) {
    auto lk = checkLock(L, 1);
    while (!lk->mu.try_lock_for(std::chrono::milliseconds(25))) {
        if (autoplayThreadIsInterrupted()) {
            return luaL_error(L, "%s", kInterruptSentinel);
        }
    }
    return 0;
}

int l_lockTryAcquire(lua_State* L) {
    auto lk = checkLock(L, 1);
    int timeoutMs = static_cast<int>(luaL_optinteger(L, 2, 0));
    bool ok = false;
    if (timeoutMs <= 0) {
        ok = lk->mu.try_lock();
    } else {
        auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
        while (true) {
            auto now = std::chrono::steady_clock::now();
            if (now >= deadline) break;
            auto rem = std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now);
            auto step = std::min(rem, std::chrono::milliseconds(25));
            if (lk->mu.try_lock_for(step.count() > 0 ? step : std::chrono::milliseconds(1))) {
                ok = true;
                break;
            }
            if (autoplayThreadIsInterrupted()) {
                return luaL_error(L, "%s", kInterruptSentinel);
            }
        }
    }
    lua_pushboolean(L, ok ? 1 : 0);
    return 1;
}

int l_lockUnlock(lua_State* L) {
    auto lk = checkLock(L, 1);
    lk->mu.unlock();
    return 0;
}

int l_lockWith(lua_State* L) {
    auto lk = checkLock(L, 1);
    luaL_checktype(L, 2, LUA_TFUNCTION);
    int extraArgs = lua_gettop(L) - 2;

    while (!lk->mu.try_lock_for(std::chrono::milliseconds(25))) {
        if (autoplayThreadIsInterrupted()) {
            return luaL_error(L, "%s", kInterruptSentinel);
        }
    }

    int baseTop = 1; // 保留 self 在槽 1，槽 2 是 fn，后面是参数
    int rc = lua_pcall(L, extraArgs, LUA_MULTRET, 0);
    lk->mu.unlock();

    if (rc != LUA_OK) {
        return lua_error(L);
    }
    return lua_gettop(L) - baseTop;
}

const luaL_Reg kLockMethods[] = {
    {"lock",    l_lockAcquire},
    {"tryLock", l_lockTryAcquire},
    {"unlock",  l_lockUnlock},
    {"with",    l_lockWith},
    {nullptr, nullptr}
};

// ==================== Channel 阻塞消息队列方法 ====================

std::shared_ptr<SharedChannel> checkChannel(lua_State* L, int idx) {
    auto* ud = static_cast<LuaChannelUd*>(luaL_checkudata(L, idx, kChannelMt));
    if (!ud || !ud->ch) {
        luaL_error(L, "无效的 Channel 句柄");
        return nullptr;
    }
    return ud->ch;
}

int l_chanGc(lua_State* L) {
    auto* ud = static_cast<LuaChannelUd*>(luaL_checkudata(L, 1, kChannelMt));
    if (ud) ud->ch.reset();
    return 0;
}

int l_chanPush(lua_State* L) {
    auto ch = checkChannel(L, 1);
    SharedValue val;
    std::string err;
    if (!luaToSharedValue(L, 2, val, err)) {
        return luaL_error(L, "Channel:push 序列化失败: %s", err.c_str());
    }
    int timeoutMs = static_cast<int>(luaL_optinteger(L, 3, -1));

    std::unique_lock<std::mutex> lk(ch->mu);
    auto hasSpace = [&]() {
        return ch->closed || ch->capacity == 0 || ch->queue.size() < ch->capacity;
    };

    if (timeoutMs < 0) {
        while (!hasSpace()) {
            if (autoplayThreadIsInterrupted()) {
                lua_pushboolean(L, 0);
                return 1;
            }
            ch->cvNotFull.wait_for(lk, std::chrono::milliseconds(25));
        }
    } else if (timeoutMs == 0) {
        if (!hasSpace()) {
            lua_pushboolean(L, 0);
            return 1;
        }
    } else {
        auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
        while (!hasSpace()) {
            if (autoplayThreadIsInterrupted()) {
                lua_pushboolean(L, 0);
                return 1;
            }
            auto now = std::chrono::steady_clock::now();
            if (now >= deadline) {
                lua_pushboolean(L, 0);
                return 1;
            }
            auto step = std::min(
                    std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now),
                    std::chrono::milliseconds(25));
            ch->cvNotFull.wait_for(lk, step.count() > 0 ? step : std::chrono::milliseconds(1));
        }
    }

    if (ch->closed) {
        lua_pushboolean(L, 0);
        return 1;
    }

    ch->queue.push_back(std::move(val));
    lk.unlock();
    ch->cvNotEmpty.notify_one();
    lua_pushboolean(L, 1);
    return 1;
}

int l_chanPop(lua_State* L) {
    auto ch = checkChannel(L, 1);
    int timeoutMs = static_cast<int>(luaL_optinteger(L, 2, -1));

    std::unique_lock<std::mutex> lk(ch->mu);
    auto hasItemOrClosed = [&]() { return !ch->queue.empty() || ch->closed; };

    if (timeoutMs < 0) {
        while (!hasItemOrClosed()) {
            if (autoplayThreadIsInterrupted()) {
                lua_pushnil(L);
                lua_pushboolean(L, 0);
                return 2;
            }
            ch->cvNotEmpty.wait_for(lk, std::chrono::milliseconds(25));
        }
    } else if (timeoutMs > 0) {
        auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeoutMs);
        while (!hasItemOrClosed()) {
            if (autoplayThreadIsInterrupted()) {
                lua_pushnil(L);
                lua_pushboolean(L, 0);
                return 2;
            }
            auto now = std::chrono::steady_clock::now();
            if (now >= deadline) break;
            auto step = std::min(
                    std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now),
                    std::chrono::milliseconds(25));
            ch->cvNotEmpty.wait_for(lk, step.count() > 0 ? step : std::chrono::milliseconds(1));
        }
    }

    if (ch->queue.empty()) {
        lua_pushnil(L);
        lua_pushboolean(L, 0);
        return 2;
    }

    SharedValue item = std::move(ch->queue.front());
    ch->queue.pop_front();
    lk.unlock();
    ch->cvNotFull.notify_one();

    pushSharedValue(L, item);
    lua_pushboolean(L, 1);
    return 2;
}

int l_chanTryPop(lua_State* L) {
    auto ch = checkChannel(L, 1);
    std::unique_lock<std::mutex> lk(ch->mu);
    if (ch->queue.empty()) {
        lua_pushnil(L);
        lua_pushboolean(L, 0);
        return 2;
    }
    SharedValue item = std::move(ch->queue.front());
    ch->queue.pop_front();
    lk.unlock();
    ch->cvNotFull.notify_one();

    pushSharedValue(L, item);
    lua_pushboolean(L, 1);
    return 2;
}

int l_chanSize(lua_State* L) {
    auto ch = checkChannel(L, 1);
    std::lock_guard<std::mutex> lk(ch->mu);
    lua_pushinteger(L, static_cast<lua_Integer>(ch->queue.size()));
    return 1;
}

int l_chanClear(lua_State* L) {
    auto ch = checkChannel(L, 1);
    {
        std::lock_guard<std::mutex> lk(ch->mu);
        ch->queue.clear();
    }
    ch->cvNotFull.notify_all();
    return 0;
}

int l_chanClose(lua_State* L) {
    auto ch = checkChannel(L, 1);
    {
        std::lock_guard<std::mutex> lk(ch->mu);
        ch->closed = true;
    }
    ch->cvNotEmpty.notify_all();
    ch->cvNotFull.notify_all();
    return 0;
}

int l_chanIsClosed(lua_State* L) {
    auto ch = checkChannel(L, 1);
    std::lock_guard<std::mutex> lk(ch->mu);
    lua_pushboolean(L, ch->closed ? 1 : 0);
    return 1;
}

const luaL_Reg kChannelMethods[] = {
    {"push",     l_chanPush},
    {"pop",      l_chanPop},
    {"tryPop",   l_chanTryPop},
    {"size",     l_chanSize},
    {"clear",    l_chanClear},
    {"close",    l_chanClose},
    {"isClosed", l_chanIsClosed},
    {nullptr, nullptr}
};

// ==================== thread.* 模块顶层函数 ====================

int spawnWithPayload(lua_State* L, ThreadLaunchPayload&& payload) {
    if (rt().shuttingDown.load(std::memory_order_acquire)) {
        return luaL_error(L, "进程正在退出，无法启动新线程");
    }

    auto slot = std::make_shared<ThreadSlot>();
    slot->id = rt().nextTid.fetch_add(1, std::memory_order_relaxed);

    {
        std::lock_guard<std::mutex> lk(rt().threadsMu);
        rt().activeThreads[slot->id] = slot;
    }

    slot->worker = std::thread(runWorkerThread, slot, std::move(payload));
    pushThreadUserdata(L, slot);
    return 1;
}

int l_threadStart(lua_State* L) {
    ThreadLaunchPayload payload;
    int t1 = lua_type(L, 1);
    if (t1 == LUA_TFUNCTION) {
        std::string err;
        if (!dumpLuaFunction(L, 1, payload.sourceData, err)) {
            return luaL_error(L, "thread.start 失败: %s", err.c_str());
        }
        payload.sourceKind = ThreadLaunchPayload::SourceKind::Bytecode;
        payload.chunkName = "@thread_fn";

        // 自动捕获并值拷贝函数引用的外层 local 变量（含 table / Lock / Channel）
        for (int n = 1;; ++n) {
            const char* upName = lua_getupvalue(L, 1, n);
            if (!upName) break;
            SharedValue uv;
            std::string uvErr;
            bool ok = luaToSharedValue(L, -1, uv, uvErr);
            lua_pop(L, 1);
            if (!ok) {
                return luaL_error(L, "thread.start 捕获外层变量 '%s' 失败: %s（请改用参数传入或 thread.set/get）",
                                  upName, uvErr.c_str());
            }
            payload.upvalues.push_back(std::move(uv));
        }
    } else if (t1 == LUA_TSTRING) {
        size_t len = 0;
        const char* code = lua_tolstring(L, 1, &len);
        payload.sourceKind = ThreadLaunchPayload::SourceKind::CodeString;
        payload.sourceData.assign(code ? code : "", len);
        payload.chunkName = "@thread_code";
    } else {
        return luaL_argerror(L, 1, "期望 Lua 函数或代码字符串");
    }

    int top = lua_gettop(L);
    for (int i = 2; i <= top; ++i) {
        SharedValue arg;
        std::string err;
        if (!luaToSharedValue(L, i, arg, err)) {
            return luaL_error(L, "thread.start 第 %d 个参数不支持跨线程传递: %s", i - 1, err.c_str());
        }
        payload.args.push_back(std::move(arg));
    }

    return spawnWithPayload(L, std::move(payload));
}

int l_threadStartFile(lua_State* L) {
    const char* path = luaL_checkstring(L, 1);
    ThreadLaunchPayload payload;
    payload.sourceKind = ThreadLaunchPayload::SourceKind::FilePath;
    payload.sourceData = path;
    payload.chunkName = std::string("@") + path;

    int top = lua_gettop(L);
    for (int i = 2; i <= top; ++i) {
        SharedValue arg;
        std::string err;
        if (!luaToSharedValue(L, i, arg, err)) {
            return luaL_error(L, "thread.startFile 第 %d 个参数不支持跨线程传递: %s", i - 1, err.c_str());
        }
        payload.args.push_back(std::move(arg));
    }

    return spawnWithPayload(L, std::move(payload));
}

int l_threadId(lua_State* L) {
    lua_pushinteger(L, t_currentSlot ? static_cast<lua_Integer>(t_currentSlot->id) : 0);
    return 1;
}

int l_threadIsInterrupted(lua_State* L) {
    lua_pushboolean(L, autoplayThreadIsInterrupted() ? 1 : 0);
    return 1;
}

int l_threadStop(lua_State* L) {
    if (void* p = luaL_testudata(L, 1, kThreadMt)) {
        auto* ud = static_cast<LuaThreadUd*>(p);
        if (ud->slot) {
            ud->slot->requestInterrupt();
            lua_pushboolean(L, 1);
            return 1;
        }
        lua_pushboolean(L, 0);
        return 1;
    }

    int64_t tid = static_cast<int64_t>(luaL_checkinteger(L, 1));
    std::shared_ptr<ThreadSlot> slot;
    {
        std::lock_guard<std::mutex> lk(rt().threadsMu);
        auto it = rt().activeThreads.find(tid);
        if (it != rt().activeThreads.end()) {
            slot = it->second;
        }
    }
    if (slot) {
        slot->requestInterrupt();
        lua_pushboolean(L, 1);
    } else {
        lua_pushboolean(L, 0);
    }
    return 1;
}

int l_threadStopAll(lua_State* L) {
    std::vector<std::shared_ptr<ThreadSlot>> list;
    {
        std::lock_guard<std::mutex> lk(rt().threadsMu);
        list.reserve(rt().activeThreads.size());
        for (const auto& kv : rt().activeThreads) {
            if (!t_currentSlot || kv.first != t_currentSlot->id) {
                list.push_back(kv.second);
            }
        }
    }
    for (auto& s : list) {
        s->requestInterrupt();
    }
    for (auto& s : list) {
        s->joinWorkerWithTimeout(3000);
    }
    lua_pushinteger(L, static_cast<lua_Integer>(list.size()));
    return 1;
}

int l_threadWaitAll(lua_State* L) {
    int timeoutMs = static_cast<int>(luaL_optinteger(L, 1, -1));
    auto deadline = std::chrono::steady_clock::now() +
                    std::chrono::milliseconds(timeoutMs > 0 ? timeoutMs : 0);

    while (true) {
        std::shared_ptr<ThreadSlot> pending;
        {
            std::lock_guard<std::mutex> lk(rt().threadsMu);
            for (const auto& kv : rt().activeThreads) {
                if (!t_currentSlot || kv.first != t_currentSlot->id) {
                    pending = kv.second;
                    break;
                }
            }
        }
        if (!pending) {
            lua_pushboolean(L, 1);
            return 1;
        }

        std::unique_lock<std::mutex> lk(pending->stateMu);
        if (timeoutMs < 0) {
            while (!pending->finished.load(std::memory_order_acquire)) {
                if (autoplayThreadIsInterrupted()) {
                    lua_pushboolean(L, 0);
                    return 1;
                }
                pending->doneCv.wait_for(lk, std::chrono::milliseconds(25));
            }
        } else {
            while (!pending->finished.load(std::memory_order_acquire)) {
                if (autoplayThreadIsInterrupted()) {
                    lua_pushboolean(L, 0);
                    return 1;
                }
                auto now = std::chrono::steady_clock::now();
                if (now >= deadline) {
                    lua_pushboolean(L, 0);
                    return 1;
                }
                auto step = std::min(
                        std::chrono::duration_cast<std::chrono::milliseconds>(deadline - now),
                        std::chrono::milliseconds(25));
                pending->doneCv.wait_for(lk, step.count() > 0 ? step : std::chrono::milliseconds(1));
            }
        }
        lk.unlock();
        pending->joinWorker();
    }
}

int l_threadCount(lua_State* L) {
    std::lock_guard<std::mutex> lk(rt().threadsMu);
    lua_pushinteger(L, static_cast<lua_Integer>(rt().activeThreads.size()));
    return 1;
}

int l_threadList(lua_State* L) {
    lua_newtable(L);
    std::lock_guard<std::mutex> lk(rt().threadsMu);
    int idx = 1;
    for (const auto& kv : rt().activeThreads) {
        lua_pushinteger(L, static_cast<lua_Integer>(kv.first));
        lua_rawseti(L, -2, idx++);
    }
    return 1;
}

// 共享 KV 存储
int l_threadSet(lua_State* L) {
    const char* key = luaL_checkstring(L, 1);
    if (lua_isnoneornil(L, 2)) {
        std::lock_guard<std::mutex> lk(rt().kvMu);
        rt().kvStore.erase(key);
        lua_pushboolean(L, 1);
        return 1;
    }
    SharedValue val;
    std::string err;
    if (!luaToSharedValue(L, 2, val, err)) {
        return luaL_error(L, "thread.set('%s') 失败: %s", key, err.c_str());
    }
    {
        std::lock_guard<std::mutex> lk(rt().kvMu);
        rt().kvStore[key] = std::move(val);
    }
    lua_pushboolean(L, 1);
    return 1;
}

int l_threadGet(lua_State* L) {
    const char* key = luaL_checkstring(L, 1);
    bool found = false;
    SharedValue copy;
    {
        std::lock_guard<std::mutex> lk(rt().kvMu);
        auto it = rt().kvStore.find(key);
        if (it != rt().kvStore.end()) {
            copy = it->second;
            found = true;
        }
    }
    if (found) {
        pushSharedValue(L, copy);
        return 1;
    }
    if (lua_gettop(L) >= 2) {
        lua_pushvalue(L, 2);
    } else {
        lua_pushnil(L);
    }
    return 1;
}

int l_threadDel(lua_State* L) {
    const char* key = luaL_checkstring(L, 1);
    std::lock_guard<std::mutex> lk(rt().kvMu);
    size_t erased = rt().kvStore.erase(key);
    lua_pushboolean(L, erased > 0 ? 1 : 0);
    return 1;
}

int l_threadClear(lua_State* L) {
    (void)L;
    std::lock_guard<std::mutex> lk(rt().kvMu);
    rt().kvStore.clear();
    return 0;
}

int l_threadAtomicAdd(lua_State* L) {
    const char* key = luaL_checkstring(L, 1);
    double delta = static_cast<double>(luaL_optnumber(L, 2, 1.0));
    double nextVal = 0.0;
    {
        std::lock_guard<std::mutex> lk(rt().kvMu);
        auto& slot = rt().kvStore[key];
        if (slot.kind == SharedValue::Kind::Number) {
            slot.numVal += delta;
        } else {
            slot.kind = SharedValue::Kind::Number;
            slot.numVal = delta;
        }
        nextVal = slot.numVal;
    }
    lua_pushnumber(L, static_cast<lua_Number>(nextVal));
    return 1;
}

// 互斥锁构造
int l_threadLock(lua_State* L) {
    const char* name = luaL_optstring(L, 1, "");
    std::shared_ptr<SharedLock> lockPtr;
    if (name && name[0] != '\0') {
        std::lock_guard<std::mutex> lk(rt().namedLocksMu);
        auto& entry = rt().namedLocks[name];
        if (!entry) {
            entry = std::make_shared<SharedLock>();
        }
        lockPtr = entry;
    } else {
        lockPtr = std::make_shared<SharedLock>();
    }
    pushLockUserdata(L, lockPtr);
    return 1;
}

// 消息通道构造
int l_threadChannel(lua_State* L) {
    const char* name = "";
    int capacity = 0;
    if (lua_type(L, 1) == LUA_TNUMBER) {
        capacity = static_cast<int>(lua_tointeger(L, 1));
    } else {
        name = luaL_optstring(L, 1, "");
        capacity = static_cast<int>(luaL_optinteger(L, 2, 0));
    }
    if (capacity < 0) capacity = 0;

    std::shared_ptr<SharedChannel> chPtr;
    if (name && name[0] != '\0') {
        std::lock_guard<std::mutex> lk(rt().namedChansMu);
        auto& entry = rt().namedChans[name];
        if (!entry) {
            entry = std::make_shared<SharedChannel>();
            entry->capacity = static_cast<size_t>(capacity);
        }
        chPtr = entry;
    } else {
        chPtr = std::make_shared<SharedChannel>();
        chPtr->capacity = static_cast<size_t>(capacity);
    }
    pushChannelUserdata(L, chPtr);
    return 1;
}

const luaL_Reg kThreadModuleFuncs[] = {
    // 大小驼峰双别名，兼顾习惯
    {"start",         l_threadStart},
    {"Start",         l_threadStart},
    {"startFile",     l_threadStartFile},
    {"StartFile",     l_threadStartFile},
    {"id",            l_threadId},
    {"Id",            l_threadId},
    {"isInterrupted", l_threadIsInterrupted},
    {"IsInterrupted", l_threadIsInterrupted},
    {"stop",          l_threadStop},
    {"Stop",          l_threadStop},
    {"stopAll",       l_threadStopAll},
    {"StopAll",       l_threadStopAll},
    {"waitAll",       l_threadWaitAll},
    {"WaitAll",       l_threadWaitAll},
    {"count",         l_threadCount},
    {"Count",         l_threadCount},
    {"list",          l_threadList},
    {"List",          l_threadList},
    {"set",           l_threadSet},
    {"Set",           l_threadSet},
    {"get",           l_threadGet},
    {"Get",           l_threadGet},
    {"del",           l_threadDel},
    {"Del",           l_threadDel},
    {"clear",         l_threadClear},
    {"Clear",         l_threadClear},
    {"atomicAdd",     l_threadAtomicAdd},
    {"AtomicAdd",     l_threadAtomicAdd},
    {"lock",          l_threadLock},
    {"Lock",          l_threadLock},
    {"channel",       l_threadChannel},
    {"Channel",       l_threadChannel},
    {nullptr, nullptr}
};

void registerMetatable(lua_State* L, const char* mtName, const luaL_Reg* methods, lua_CFunction gcFn) {
    if (luaL_newmetatable(L, mtName)) {
        lua_newtable(L);
        luaL_setfuncs(L, methods, 0);
        lua_setfield(L, -2, "__index");
        lua_pushcfunction(L, gcFn);
        lua_setfield(L, -2, "__gc");
    }
    lua_pop(L, 1);
}

} // namespace

void setLuaThreadStateInitializer(AutoPlayStateInitFn initFn) {
    rt().initFn = initFn;
}

bool autoplayThreadIsInterrupted() {
    if (rt().shuttingDown.load(std::memory_order_acquire)) {
        return true;
    }
    if (t_currentSlot) {
        return t_currentSlot->interrupted.load(std::memory_order_acquire);
    }
    return false;
}

bool autoplayThreadSleepMs(long ms) {
    if (ms <= 0) {
        return !autoplayThreadIsInterrupted();
    }
    if (!t_currentSlot) {
        std::this_thread::sleep_for(std::chrono::milliseconds(ms));
        return !rt().shuttingDown.load(std::memory_order_acquire);
    }
    std::unique_lock<std::mutex> lk(t_currentSlot->stateMu);
    bool wokeByInterrupt = t_currentSlot->wakeCv.wait_for(
            lk,
            std::chrono::milliseconds(ms),
            []() {
                return t_currentSlot->interrupted.load(std::memory_order_acquire) ||
                       rt().shuttingDown.load(std::memory_order_acquire);
            });
    return !wokeByInterrupt;
}

void registerLuaThreadApi(lua_State* L) {
    registerMetatable(L, kThreadMt, kThreadHandleMethods, l_threadHandleGc);
    registerMetatable(L, kLockMt, kLockMethods, l_lockGc);
    registerMetatable(L, kChannelMt, kChannelMethods, l_chanGc);

    lua_newtable(L);
    luaL_setfuncs(L, kThreadModuleFuncs, 0);
    lua_setglobal(L, "thread");
}

void shutdownLuaThreads() {
    rt().shuttingDown.store(true, std::memory_order_release);

    std::vector<std::shared_ptr<ThreadSlot>> pending;
    {
        std::lock_guard<std::mutex> lk(rt().threadsMu);
        for (const auto& kv : rt().activeThreads) {
            pending.push_back(kv.second);
        }
        rt().activeThreads.clear();
    }
    for (auto& s : pending) {
        s->requestInterrupt();
    }
    for (auto& s : pending) {
        if (!s->joinWorkerWithTimeout(1500)) {
            s->detachIfJoinable();
        }
    }

    {
        std::lock_guard<std::mutex> lk(rt().namedChansMu);
        for (auto& kv : rt().namedChans) {
            if (kv.second) {
                std::lock_guard<std::mutex> clk(kv.second->mu);
                kv.second->closed = true;
                kv.second->cvNotEmpty.notify_all();
                kv.second->cvNotFull.notify_all();
            }
        }
        rt().namedChans.clear();
    }
    {
        std::lock_guard<std::mutex> lk(rt().namedLocksMu);
        rt().namedLocks.clear();
    }
    {
        std::lock_guard<std::mutex> lk(rt().kvMu);
        rt().kvStore.clear();
    }
}
