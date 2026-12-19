cmake_minimum_required(VERSION 3.22.1)
project(phone_as_webcam_opus LANGUAGES C CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)

set(OPUS_BUILD_TESTING OFF CACHE BOOL "" FORCE)
set(OPUS_BUILD_PROGRAMS OFF CACHE BOOL "" FORCE)
set(OPUS_BUILD_SHARED_LIBRARY OFF CACHE BOOL "" FORCE)
set(OPUS_BUILD_FRAMEWORK OFF CACHE BOOL "" FORCE)
set(OPUS_X86_MAY_HAVE_SSE4_1 OFF CACHE BOOL "" FORCE)
set(OPUS_X86_MAY_HAVE_SSE2 OFF CACHE BOOL "" FORCE)
set(OPUS_X86_PRESUME_SSE OFF CACHE BOOL "" FORCE)
set(OPUS_X86_PRESUME_SSE2 OFF CACHE BOOL "" FORCE)
set(OPUS_X86_PRESUME_SSE4_1 OFF CACHE BOOL "" FORCE)
set(OPUS_DISABLE_INTRINSICS ON CACHE BOOL "" FORCE)

add_subdirectory(third_party/opus EXCLUDE_FROM_ALL)

add_library(opus_jni SHARED opus_jni.cpp)
target_include_directories(opus_jni PRIVATE third_party/opus/include)
target_link_libraries(opus_jni PRIVATE opus log)
target_link_options(opus_jni PRIVATE "-Wl,-z,max-page-size=16384")
