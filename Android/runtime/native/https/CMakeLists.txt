cmake_minimum_required(VERSION 3.18)
project(autoplay_https LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(autoplay_https SHARED
    src/https_api.cpp
)

target_include_directories(autoplay_https
    PUBLIC "${CMAKE_CURRENT_SOURCE_DIR}/include"
)

target_compile_options(autoplay_https PRIVATE
    -Oz
    -fno-exceptions
    -fno-rtti
    -ffunction-sections
    -fdata-sections
    -fvisibility=hidden
    -Wall
    -Wextra
)

target_link_options(autoplay_https PRIVATE
    -Wl,--gc-sections
    -Wl,--exclude-libs,ALL
    -s
)

target_link_libraries(autoplay_https PRIVATE
    z
    dl
)
