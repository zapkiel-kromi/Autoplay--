cmake_minimum_required(VERSION 3.18)
project(autoplay_touch LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

add_library(autoplay_touch SHARED
    src/device_profile.cpp
    src/human_motion.cpp
    src/uinput_driver.cpp
    src/uhid_driver.cpp
    src/touch_api.cpp
)

target_include_directories(autoplay_touch
    PUBLIC  "${CMAKE_CURRENT_SOURCE_DIR}/include"
    PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src"
)

target_compile_options(autoplay_touch PRIVATE
    -O2
    -Wall
    -Wextra
    -fvisibility=hidden
)

# 静态链接 C++ 运行时，保证 libautoplay_touch.so 独立推送到 /data/local/tmp/ 零外部 .so 依赖
target_link_options(autoplay_touch PRIVATE
    -Wl,--exclude-libs,ALL
    -s
)

target_link_libraries(autoplay_touch PRIVATE
    log
)
