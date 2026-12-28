cmake_minimum_required(VERSION 3.18)
project(autoplay_yolo LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

if(NOT DEFINED NCNN_ROOT)
    set(NCNN_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../../../third_party/ncnn-android-shared")
endif()

if(NOT DEFINED ANDROID_ABI)
    message(FATAL_ERROR "ANDROID_ABI must be specified when building autoplay_yolo")
endif()

set(ncnn_DIR "${NCNN_ROOT}/${ANDROID_ABI}/lib/cmake/ncnn")
find_package(ncnn REQUIRED)

add_library(autoplay_yolo SHARED
    src/yolo_engine.cpp
)

target_include_directories(autoplay_yolo
    PUBLIC  "${CMAKE_CURRENT_SOURCE_DIR}/include"
    PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src"
)

target_compile_options(autoplay_yolo PRIVATE
    -O3
    -fno-exceptions
    -fno-rtti
    -ffunction-sections
    -fdata-sections
    -fvisibility=hidden
    -Wall
    -Wextra
    -Wno-unused-parameter
)

target_link_options(autoplay_yolo PRIVATE
    -Wl,--enable-new-dtags
    -Wl,-rpath,$ORIGIN
    -Wl,--gc-sections
    -Wl,--exclude-libs,ALL
    -s
)

target_link_libraries(autoplay_yolo PRIVATE
    ncnn
    m
    log
)
