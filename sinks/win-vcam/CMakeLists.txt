cmake_minimum_required(VERSION 3.20)
project(phone_as_webcam_vcam LANGUAGES CXX)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

if(NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
    set(CMAKE_BUILD_TYPE Release)
endif()

# Link the CRT statically so the DLL can be loaded into any consumer process
# without a Visual C++ redistributable dependency.
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

set(VCAM_COMMON_DEFS UNICODE _UNICODE NOMINMAX _CRT_SECURE_NO_WARNINGS)
set(VCAM_COMMON_OPTS /W4 /permissive- /EHsc /utf-8)

add_library(phone_as_webcam_vcam SHARED
    src/vcam_shm.cpp
    src/vcam_convert.cpp
    src/vcam_caps.cpp
    src/vcam_enum.cpp
    src/vcam_pin.cpp
    src/vcam_filter.cpp
    src/vcam_dll.cpp
    src/vcam.def
)
target_compile_definitions(phone_as_webcam_vcam PRIVATE ${VCAM_COMMON_DEFS})
target_compile_options(phone_as_webcam_vcam PRIVATE ${VCAM_COMMON_OPTS})
target_link_libraries(phone_as_webcam_vcam PRIVATE strmiids ole32 oleaut32 uuid advapi32)
set_target_properties(phone_as_webcam_vcam PROPERTIES
    PREFIX ""
    OUTPUT_NAME "phone_as_webcam_vcam"
    ARCHIVE_OUTPUT_DIRECTORY "${CMAKE_BINARY_DIR}/lib"
)

# Test-only synthetic SHM publisher (not registered as a camera).
add_executable(vcam-shm-pub tools/vcam_shm_pub.cpp)
target_compile_definitions(vcam-shm-pub PRIVATE ${VCAM_COMMON_DEFS})
target_compile_options(vcam-shm-pub PRIVATE ${VCAM_COMMON_OPTS})
set_target_properties(vcam-shm-pub PROPERTIES
    OUTPUT_NAME "vcam-shm-pub"
)

# Emit both binaries directly into build/bin regardless of the chosen config.
foreach(cfg IN ITEMS Debug Release RelWithDebInfo MinSizeRel)
    string(TOUPPER "${cfg}" cfg_upper)
    set_target_properties(phone_as_webcam_vcam PROPERTIES
        RUNTIME_OUTPUT_DIRECTORY_${cfg_upper} "${CMAKE_BINARY_DIR}/bin"
        LIBRARY_OUTPUT_DIRECTORY_${cfg_upper} "${CMAKE_BINARY_DIR}/bin"
    )
    set_target_properties(vcam-shm-pub PROPERTIES
        RUNTIME_OUTPUT_DIRECTORY_${cfg_upper} "${CMAKE_BINARY_DIR}/bin"
    )
endforeach()
