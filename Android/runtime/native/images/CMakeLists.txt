cmake_minimum_required(VERSION 3.18)
project(autoplay_images LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(autoplay_images SHARED
    src/stream_decoder.cpp
    src/image_codec.cpp
    src/image_ops.cpp
    src/image_match.cpp
    src/images_api.cpp
)

target_include_directories(autoplay_images
    PUBLIC  "${CMAKE_CURRENT_SOURCE_DIR}/include"
    PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src"
)

target_compile_options(autoplay_images PRIVATE
    -O3
    -Wall
    -Wextra
    -fvisibility=hidden
)

# 静态链接 C++ 运行时，仅依赖系统自带 libz / libdl / libm / liblog（运行时 dlopen libmediandk.so）
target_link_options(autoplay_images PRIVATE
    -Wl,--exclude-libs,ALL
    -s
)

target_link_libraries(autoplay_images PRIVATE
    z
    dl
    m
    log
)
