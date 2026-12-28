#!/usr/bin/env python3
"""
打包构建内嵌极简 Lua 代理头文件：
  embedded_sdk.h : 单文件通用 Lua 代理 (Android/runtime/lua-sdk/autoplay.lua) 预编译字节码
"""

import argparse
import os
import subprocess
import sys

XOR_KEY = 0x5A
SDK_ENTRY = "autoplay.lua"


def compile_luajit_bytecode(luajit_exe: str, lua_script: str, out_bc: str) -> bytes:
    host_dir = os.path.dirname(os.path.abspath(luajit_exe))
    env = os.environ.copy()
    env["LUA_PATH"] = os.path.join(host_dir, "?.lua") + ";" + os.path.join(host_dir, "jit", "?.lua") + ";;"

    cmd = [luajit_exe, "-b", "-s", lua_script, out_bc]
    proc = subprocess.run(cmd, cwd=host_dir, env=env, capture_output=True, text=True)
    if proc.returncode != 0:
        raise RuntimeError(
            f"LuaJIT 编译字节码失败:\nCMD: {' '.join(cmd)}\nSTDOUT: {proc.stdout}\nSTDERR: {proc.stderr}"
        )

    with open(out_bc, "rb") as f:
        return f.read()


def format_c_array(name: str, data: bytes, xor_key: int) -> str:
    encoded = bytes(b ^ xor_key for b in data)
    lines = [f"static const uint8_t {name}[] = {{"]
    for i in range(0, len(encoded), 16):
        chunk = encoded[i:i + 16]
        hex_str = ", ".join(f"0x{b:02x}" for b in chunk)
        lines.append(f"    {hex_str},")
    lines.append("};")
    lines.append(f"static const size_t {name}Size = {len(encoded)}u;")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--abi", required=True, choices=["arm64-v8a", "armeabi-v7a", "x86_64", "x86"])
    parser.add_argument("--luajit-host-dir", required=True)
    parser.add_argument("--lua-sdk-dir", required=True)
    parser.add_argument("--out-dir", required=True)
    args = parser.parse_args()

    is_64bit = args.abi in ("arm64-v8a", "x86_64")
    luajit_exe = os.path.join(args.luajit_host_dir, "luajit-64.exe" if is_64bit else "luajit-32.exe")
    if not os.path.isfile(luajit_exe):
        raise FileNotFoundError(f"未找到宿主机 LuaJIT 编译器: {luajit_exe}")

    src_path = os.path.join(os.path.abspath(args.lua_sdk_dir), SDK_ENTRY)
    if not os.path.isfile(src_path):
        raise FileNotFoundError(f"缺少极简 Lua 代理文件: {src_path}")

    os.makedirs(args.out_dir, exist_ok=True)
    sdk_bc_path = os.path.join(args.out_dir, f"autoplay_sdk_{args.abi}.ljbc")
    sdk_bc_bytes = compile_luajit_bytecode(luajit_exe, src_path, sdk_bc_path)

    sdk_header_path = os.path.join(args.out_dir, "embedded_sdk.h")
    with open(sdk_header_path, "w", encoding="utf-8", newline="\n") as f:
        f.write(
            "#pragma once\n#include <cstddef>\n#include <cstdint>\n\n"
            f"// Auto-generated Thin Lua Proxy Bytecode for ABI={args.abi}\n"
            f"static const uint8_t kSdkXorKey = 0x{XOR_KEY:02x};\n\n"
            + format_c_array("kEmbeddedSdkBc", sdk_bc_bytes, XOR_KEY)
            + "\n"
        )

    print(
        f"[Pack] ABI={args.abi} | LuaJIT={'64-bit(GC64)' if is_64bit else '32-bit'} "
        f"| ProxyBC={len(sdk_bc_bytes)}B"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
