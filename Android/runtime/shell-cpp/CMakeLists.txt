cmake_minimum_required(VERSION 3.18)
project(autoplay_shell LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

if(NOT DEFINED LUAJIT_PREBUILT_DIR)
    message(FATAL_ERROR "请传入 LUAJIT_PREBUILT_DIR")
endif()

if(NOT DEFINED GENERATED_ASSETS_DIR)
    message(FATAL_ERROR "请传入 GENERATED_ASSETS_DIR")
endif()

set(LUAJIT_LIB "${LUAJIT_PREBUILT_DIR}/android/${ANDROID_ABI}/libluajit.a")
if(NOT EXISTS "${LUAJIT_LIB}")
    message(FATAL_ERROR "未找到对应 ABI 的 LuaJIT 静态库: ${LUAJIT_LIB}")
endif()

# 唯一轻量外壳：仅含极简启动器 + LuaJIT + 18KB 单文件代理字节码；
# 运行依赖 (libautoplay.so / autoplay.dex / autoplay-uihost.apk / 各子 .so) 由 IDE「同步资源」或 APBK0001 提供
set(AUTOPLAY_SHELL_SOURCES
    src/main.cpp
    src/bundle_extractor.cpp
    src/lua_thread.cpp
)

add_executable(autoplay ${AUTOPLAY_SHELL_SOURCES})
target_include_directories(autoplay PRIVATE
    "${LUAJIT_PREBUILT_DIR}/include"
    "${GENERATED_ASSETS_DIR}"
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${CMAKE_CURRENT_SOURCE_DIR}/../core/include"
    "${CMAKE_CURRENT_SOURCE_DIR}/../core/src"
)
target_compile_definitions(autoplay PRIVATE
    AUTOPLAY_TARGET_ABI="${ANDROID_ABI}"
)
target_compile_options(autoplay PRIVATE
    -Oz
    -fno-exceptions
    -fno-rtti
    -ffunction-sections
    -fdata-sections
    -fvisibility=hidden
    -Wall
    -Wextra
)
target_link_options(autoplay PRIVATE
    -Wl,--gc-sections
    -Wl,--exclude-libs,ALL
    -s
)
target_link_libraries(autoplay PRIVATE
    "${LUAJIT_LIB}"
    z
    dl
    m
    log
)
