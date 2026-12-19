cmake_minimum_required(VERSION 3.20)
project(phone_as_webcam_mf_vcam LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

if(NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
    set(CMAKE_BUILD_TYPE Release)
endif()

# Static CRT so the DLL can be loaded by the FrameServer service without a
# Visual C++ redistributable dependency.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

set(VCAM_MF_COMMON_DEFS UNICODE _UNICODE NOMINMAX _CRT_SECURE_NO_WARNINGS)
set(VCAM_MF_COMMON_OPTS /W4 /permissive- /EHsc /utf-8)

add_library(phone_as_webcam_mf_vcam SHARED
    src/cross_shm_reader.cpp
    src/frame_source.cpp
    src/mf_media_stream.cpp
    src/mf_media_source.cpp
    src/mf_activate.cpp
    src/mf_dll.cpp
    src/mf_vcam.def
    ../win-vcam/src/vcam_convert.cpp
)
target_include_directories(phone_as_webcam_mf_vcam PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${CMAKE_CURRENT_SOURCE_DIR}/../win-vcam/src"
)
target_compile_definitions(phone_as_webcam_mf_vcam PRIVATE ${VCAM_MF_COMMON_DEFS})
target_compile_options(phone_as_webcam_mf_vcam PRIVATE ${VCAM_MF_COMMON_OPTS})
target_link_libraries(phone_as_webcam_mf_vcam PRIVATE
    mf mfplat mfuuid mfsensorgroup ole32 oleaut32 uuid advapi32 propsys
)
set_target_properties(phone_as_webcam_mf_vcam PROPERTIES
    PREFIX ""
    OUTPUT_NAME "phone_as_webcam_mf_vcam"
    ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/lib"
)

# Registrar / inspection CLI (register-com, unregister-com, register-camera,
# unregister-camera, status).
add_executable(phone-as-webcam-vcam-mf tools/mf_vcam_registrar.cpp)
target_include_directories(phone-as-webcam-vcam-mf PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_compile_definitions(phone-as-webcam-vcam-mf PRIVATE ${VCAM_MF_COMMON_DEFS})
target_compile_options(phone-as-webcam-vcam-mf PRIVATE ${VCAM_MF_COMMON_OPTS})
target_link_libraries(phone-as-webcam-vcam-mf PRIVATE mf mfplat mfuuid mfsensorgroup ole32 oleaut32 uuid advapi32)

# End-to-end reader tool: activates the registered MF virtual camera and reads
# frames through MF Source Reader (the same media-source path Chromium uses).
add_executable(mf-vcam-reader tools/mf_vcam_reader.cpp)
target_include_directories(mf-vcam-reader PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_compile_definitions(mf-vcam-reader PRIVATE ${VCAM_MF_COMMON_DEFS})
target_compile_options(mf-vcam-reader PRIVATE ${VCAM_MF_COMMON_OPTS})
target_link_libraries(mf-vcam-reader PRIVATE mf mfplat mfuuid mfsensorgroup mfreadwrite ole32 oleaut32 uuid advapi32)

# In-process media source self-test (no registration/admin required).
add_executable(mf-vcam-selftest tests/mf_vcam_selftest.cpp)
target_include_directories(mf-vcam-selftest PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/src")
target_compile_definitions(mf-vcam-selftest PRIVATE ${VCAM_MF_COMMON_DEFS})
target_compile_options(mf-vcam-selftest PRIVATE ${VCAM_MF_COMMON_OPTS})
target_link_libraries(mf-vcam-selftest PRIVATE mf mfplat mfuuid mfsensorgroup ole32 oleaut32 uuid advapi32)

# Emit all binaries directly into build/bin regardless of the chosen config.
foreach(cfg IN ITEMS Debug Release RelWithDebInfo MinSizeRel)
    string(TOUPPER "${cfg}" cfg_upper)
    foreach(target IN ITEMS phone_as_webcam_mf_vcam phone-as-webcam-vcam-mf mf-vcam-reader mf-vcam-selftest)
        set_target_properties(${target} PROPERTIES
            RUNTIME_OUTPUT_DIRECTORY_${cfg_upper} "${CMAKE_BINARY_DIR}/bin"
            LIBRARY_OUTPUT_DIRECTORY_${cfg_upper} "${CMAKE_BINARY_DIR}/bin"
        )
    endforeach()
endforeach()
