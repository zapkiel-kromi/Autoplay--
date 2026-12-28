cmake_minimum_required(VERSION 3.18)
project(autoplay_sys LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(autoplay_sys SHARED
    src/sys_api.cpp
)

target_include_directories(autoplay_sys
    PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/include"
)

target_compile_options(autoplay_sys PRIVATE
    -Oz
    -fno-exceptions
    -fno-rtti
    -ffunction-sections
    -fdata-sections
    -fvisibility=hidden
    -Wall
    -Wextra
)

target_link_options(autoplay_sys PRIVATE
    -Wl,--gc-sections
    -Wl,--exclude-libs,ALL
    -s
)

target_link_libraries(autoplay_sys PRIVATE
    log
    m
)
