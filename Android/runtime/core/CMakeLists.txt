cmake_minimum_required(VERSION 3.18)
project(autoplay_core LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(autoplay SHARED
    src/autoplay_core.cpp
    src/dex_bridge.cpp
    src/xml_ui.cpp
    src/ap_invoke.cpp
)

target_include_directories(autoplay
    PUBLIC
        "${CMAKE_CURRENT_SOURCE_DIR}/include"
    PRIVATE
        "${CMAKE_CURRENT_SOURCE_DIR}/src"
        "${CMAKE_CURRENT_SOURCE_DIR}/../native/images/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/../native/https/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/../native/ppocr/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/../native/yolo/include"
        "${CMAKE_CURRENT_SOURCE_DIR}/../native/files/include"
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
    z
    dl
    m
    log
)
