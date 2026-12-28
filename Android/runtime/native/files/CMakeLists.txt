cmake_minimum_required(VERSION 3.18)
project(autoplay_files LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(autoplay_files SHARED
    src/md5.cpp
    src/files_api.cpp
)

target_include_directories(autoplay_files
    PUBLIC  "${CMAKE_CURRENT_SOURCE_DIR}/include"
    PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src"
)

target_compile_options(autoplay_files PRIVATE
    -O2
    -Wall
    -Wextra
    -fvisibility=hidden
)

# 静态链接 C++ 运行时，推送到 /data/local/tmp/libautoplay_files.so 零外部依赖
target_link_options(autoplay_files PRIVATE
    -Wl,--exclude-libs,ALL
    -s
)
