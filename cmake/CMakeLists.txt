cmake_minimum_required(VERSION 3.25)

# Standalone CMake build for Ladybird's LibJS and its minimal required support libraries
# (AK, LibThreading, LibTextCodec, LibSyntax, LibUnicode, LibCore, LibGC, LibJS)
# plus the thin Eno C++ FFI bridge (`eno_js_bridge`).
# Intentionally excludes LibWeb, LibGfx, LibMedia, LibWasm, Qt, Skia, FFmpeg, and UI targets.

get_filename_component(ENO_ROOT_DIR "${CMAKE_CURRENT_SOURCE_DIR}/.." ABSOLUTE)
set(LADYBIRD_SOURCE_DIR "${ENO_ROOT_DIR}/vendor/ladybird" CACHE PATH "Path to Ladybird source tree")
set(ENO_DEPS_DIR "${ENO_ROOT_DIR}/vendor/deps" CACHE PATH "Path to minimal C++ dependencies")

project(eno_libjs
    VERSION 0.1.0
    LANGUAGES C CXX
    DESCRIPTION "Minimal LibJS build for Eno runtime"
)

set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
if (POLICY CMP0174)
    cmake_policy(SET CMP0174 NEW)
endif()

list(APPEND CMAKE_MODULE_PATH "${LADYBIRD_SOURCE_DIR}/Meta/CMake")
include(use_linker)

if (APPLE AND NOT CMAKE_OSX_DEPLOYMENT_TARGET)
    set(CMAKE_OSX_DEPLOYMENT_TARGET 14.4)
endif()
if (APPLE AND NOT CMAKE_OSX_SYSROOT)
    set(CMAKE_OSX_SYSROOT macosx)
endif()

# Bypass rustup's `rust-toolchain.toml` version pin when invoked inside vendor/ladybird by
# resolving the active rustc/cargo toolchain binaries directly if not already provided.
if (NOT RUST_RUSTC OR NOT RUST_CARGO)
    find_program(ENO_RUSTC_SHIM rustc REQUIRED)
    execute_process(
        COMMAND "${ENO_RUSTC_SHIM}" --print sysroot
        OUTPUT_VARIABLE ENO_RUST_SYSROOT
        OUTPUT_STRIP_TRAILING_WHITESPACE
        RESULT_VARIABLE ENO_RUSTC_SYSROOT_RES
    )
    if (ENO_RUSTC_SYSROOT_RES EQUAL 0 AND EXISTS "${ENO_RUST_SYSROOT}/bin/rustc" AND EXISTS "${ENO_RUST_SYSROOT}/bin/cargo")
        set(RUST_RUSTC "${ENO_RUST_SYSROOT}/bin/rustc" CACHE FILEPATH "Direct path to rustc binary")
        set(RUST_CARGO "${ENO_RUST_SYSROOT}/bin/cargo" CACHE FILEPATH "Direct path to cargo binary")
    endif()
endif()

# Configure Ladybird options for pure LibJS (no browser UI / graphics / media / fuzzers / tests).
set(BUILD_SHARED_LIBS ON CACHE BOOL "" FORCE)
set(LADYBIRD_BASELINE_CPU_TARGET ON CACHE BOOL "" FORCE)
set(ENABLE_GUI_TARGETS OFF CACHE BOOL "" FORCE)
set(ENABLE_CLANG_PLUGINS OFF CACHE BOOL "" FORCE)
set(ENABLE_VAAPI OFF CACHE BOOL "" FORCE)
set(ENABLE_NETWORK_DOWNLOADS OFF CACHE BOOL "" FORCE)
set(ENABLE_INSTALL_HEADERS OFF CACHE BOOL "" FORCE)
set(LADYBIRD_ENABLE_CPPTRACE OFF CACHE BOOL "" FORCE)
set(LADYBIRD_ENABLE_UPDATE_CHECK OFF CACHE BOOL "" FORCE)
set(LADYBIRD_ENABLE_CCACHE OFF CACHE BOOL "" FORCE)
set(LADYBIRD_CARGO_REPLAY OFF CACHE BOOL "" FORCE)
set(BUILD_TESTING OFF CACHE BOOL "" FORCE)

include(cmake_options)
include(lagom_install_options)

# Build third-party C++ support dependencies before applying Ladybird's strict -Werror flags.
set(CMAKE_CXX_STANDARD 23)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)

# 1. fast_float (header-only)
set(FASTFLOAT_TEST OFF CACHE BOOL "" FORCE)
set(FASTFLOAT_INSTALL OFF CACHE BOOL "" FORCE)
add_subdirectory("${ENO_DEPS_DIR}/fast_float" deps/fast_float EXCLUDE_FROM_ALL)

# 2. simdutf
set(SIMDUTF_TESTS OFF CACHE BOOL "" FORCE)
set(SIMDUTF_TOOLS OFF CACHE BOOL "" FORCE)
set(SIMDUTF_ICONV OFF CACHE BOOL "" FORCE)
set(SIMDUTF_BENCHMARKS OFF CACHE BOOL "" FORCE)
add_subdirectory("${ENO_DEPS_DIR}/simdutf" deps/simdutf EXCLUDE_FROM_ALL)

# 3. zmij
set(ZMIJ_TEST OFF CACHE BOOL "" FORCE)
set(ZMIJ_EXAMPLE OFF CACHE BOOL "" FORCE)
add_subdirectory("${ENO_DEPS_DIR}/zmij" deps/zmij EXCLUDE_FROM_ALL)

# 4. mimalloc (non-overriding allocator used explicitly via AK::kmalloc)
set(MI_OVERRIDE OFF CACHE BOOL "" FORCE)
set(MI_USE_CXX ON CACHE BOOL "" FORCE)
set(MI_BUILD_OBJECT OFF CACHE BOOL "" FORCE)
set(MI_BUILD_TESTS OFF CACHE BOOL "" FORCE)
set(MI_BUILD_SHARED ON CACHE BOOL "" FORCE)
set(MI_BUILD_STATIC OFF CACHE BOOL "" FORCE)
set(MI_INSTALL_TOPLEVEL ON CACHE BOOL "" FORCE)
set(MI_NO_PADDING ON CACHE BOOL "" FORCE)
add_subdirectory("${ENO_DEPS_DIR}/mimalloc" deps/mimalloc EXCLUDE_FROM_ALL)

# 5. LLVM libc header-only math library
set(LLVM_LIBC_INCLUDE_DIR "${ENO_DEPS_DIR}/llvm-libc/include" CACHE PATH "" FORCE)

# Apply Ladybird compiler/linker flags and helper macros.
include(compile_options)

find_package(Threads REQUIRED)
find_package(Backtrace)
find_package(Git REQUIRED)
find_package(Python3 REQUIRED COMPONENTS Interpreter)
find_package(ICU REQUIRED COMPONENTS data i18n uc)

include(revision)

if (ENABLE_COMPILETIME_FORMAT_CHECK)
    add_compile_definitions(ENABLE_COMPILETIME_FORMAT_CHECK)
endif()

add_library(JSClangPlugin INTERFACE)
add_library(GenericClangPlugin INTERFACE)

include_directories(${LADYBIRD_SOURCE_DIR})
include_directories(${LADYBIRD_SOURCE_DIR}/Libraries)
include_directories(${CMAKE_BINARY_DIR})
include_directories(${CMAKE_BINARY_DIR}/Libraries)

include(lagom_install)
include(rust_crate)
# Limit concurrent link jobs without letting rust_crate.cmake overwrite JOB_POOLS.
set_property(GLOBAL APPEND PROPERTY JOB_POOLS link_pool=1)
set(CMAKE_JOB_POOL_LINK link_pool)
# Host rustc newer than Ladybird's pinned toolchain emits new deprecation lints (e.g. Atomic::fetch_update).
string(REPLACE "-Dwarnings" "-Awarnings" RUSTC_TARGET_FLAGS "${RUSTC_TARGET_FLAGS}")
include(targets)

add_lagom_library_install_rules(GenericClangPlugin)
add_lagom_library_install_rules(JSClangPlugin)

set(LIBJS_FOLDED_INTO_LIBWEB OFF)

add_subdirectory("${LADYBIRD_SOURCE_DIR}/AK" AK)
add_subdirectory("${LADYBIRD_SOURCE_DIR}/Libraries/LibThreading" Libraries/LibThreading)
add_subdirectory("${LADYBIRD_SOURCE_DIR}/Libraries/LibTextCodec" Libraries/LibTextCodec)
add_subdirectory("${LADYBIRD_SOURCE_DIR}/Libraries/LibUnicode" Libraries/LibUnicode)
add_subdirectory("${LADYBIRD_SOURCE_DIR}/Libraries/LibCore" Libraries/LibCore)
add_subdirectory("${LADYBIRD_SOURCE_DIR}/Libraries/LibGC" Libraries/LibGC)
add_subdirectory("${LADYBIRD_SOURCE_DIR}/Libraries/LibJS" Libraries/LibJS)

# Ensure Ladybird's internal Rust staticlibs do not leak std symbols out of their respective shared libraries.
if (LINUX AND BUILD_SHARED_LIBS)
    foreach(rust_pair IN ITEMS
        "LibTextCodec:libtextcodec_rust"
        "LibUnicode:libunicode_rust"
        "LibGC:libgc_rust"
    )
        string(REPLACE ":" ";" pair_list "${rust_pair}")
        list(GET pair_list 0 cpp_lib)
        list(GET pair_list 1 rust_lib)
        get_target_property(rust_archive ${rust_lib} IMPORTED_LOCATION)
        cmake_path(GET rust_archive FILENAME rust_archive_name)
        target_link_options(${cpp_lib} PRIVATE "LINKER:--exclude-libs,${rust_archive_name}")
    endforeach()
endif()

import_js_runtime_program_crate(
    MANIFEST_PATH ../crates/eno-js-shim/Cargo.toml
    CRATE_NAME eno_js_shim
)

add_library(eno_js_bridge SHARED
    "${ENO_ROOT_DIR}/crates/eno-js/cpp/eno_js_bridge.cpp"
)
target_include_directories(eno_js_bridge PUBLIC
    "${ENO_ROOT_DIR}/crates/eno-js/cpp"
)
target_compile_definitions(eno_js_bridge PRIVATE LibJS_EXPORTS)
target_link_libraries(eno_js_bridge PRIVATE
    eno_js_shim_libraries
    LibUnicode
)
set_target_properties(eno_js_bridge PROPERTIES
    CXX_STANDARD 23
    CXX_STANDARD_REQUIRED ON
    CXX_EXTENSIONS OFF
    POSITION_INDEPENDENT_CODE ON
    BUILD_RPATH "$ORIGIN"
    INSTALL_RPATH "$ORIGIN"
)
