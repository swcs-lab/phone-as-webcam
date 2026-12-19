cmake_minimum_required(VERSION 3.20)
project(paw_audio_shm_writer LANGUAGES CXX)

# User-mode synthetic PCM producer for the virtual microphone SHM contract.
# The kernel driver is built separately (src/driver.vcxproj via WDK MSBuild).
add_executable(paw_audio_shm_writer paw_audio_shm_writer.cpp)
target_include_directories(paw_audio_shm_writer PRIVATE ../src)
target_compile_features(paw_audio_shm_writer PRIVATE cxx_std_17)

if(MSVC)
    target_compile_options(paw_audio_shm_writer PRIVATE /W4 /WX)
    target_compile_definitions(paw_audio_shm_writer PRIVATE _CRT_SECURE_NO_WARNINGS UNICODE _UNICODE)
endif()
