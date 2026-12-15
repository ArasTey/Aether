# Wraps the NDK's own toolchain file for cross-compiling the Rust dependencies
# that build C with CMake.
#
# Why this file exists:
#
# cargo-mobile2, the Android build layer behind `tauri android`, exports
# `TARGET_CC`/`TARGET_CXX` pointing at the NDK's versioned compiler wrapper
# (for example `aarch64-linux-android24-clang`). boring-sys reads those and
# passes them to CMake as `-DCMAKE_C_COMPILER`. The NDK toolchain file, however,
# always selects its own unversioned `clang` driver and ignores that value, so
# the first configure writes one compiler into the cache and the second one
# (boring-sys configures once per target library) asks for the other. CMake then
# deletes the cache and reconfigures without the toolchain, which falls back to
# the host platform and fails with flags the Android compiler rejects:
#
#   clang: error: unsupported option '-arch' for target 'aarch64-linux-android24'
#
# Pointing `CMAKE_TOOLCHAIN_FILE` at this file makes boring-sys skip its own
# CMake defines entirely (it treats the toolchain as externally supplied), so
# only the NDK toolchain decides which compiler and sysroot to use.
#
# `ANDROID_ABI` has to be set here because it is no longer supplied by the crate
# that used to do it; derive it from the Rust target being compiled.

if(NOT "$ENV{CARGO_CFG_TARGET_OS}" STREQUAL "android")
  # Also reached if a host build script happens to inherit this variable.
  return()
endif()

if(NOT ANDROID_ABI)
  if("$ENV{CARGO_CFG_TARGET_ARCH}" STREQUAL "aarch64")
    set(ANDROID_ABI arm64-v8a)
  elseif("$ENV{CARGO_CFG_TARGET_ARCH}" STREQUAL "arm")
    set(ANDROID_ABI armeabi-v7a)
  elseif("$ENV{CARGO_CFG_TARGET_ARCH}" STREQUAL "x86")
    set(ANDROID_ABI x86)
  elseif("$ENV{CARGO_CFG_TARGET_ARCH}" STREQUAL "x86_64")
    set(ANDROID_ABI x86_64)
  else()
    message(FATAL_ERROR "No Android ABI for architecture '$ENV{CARGO_CFG_TARGET_ARCH}'")
  endif()
endif()

if("$ENV{ANDROID_NDK_HOME}" STREQUAL "")
  message(FATAL_ERROR "ANDROID_NDK_HOME is not set; run the build through Client/android/build.sh")
endif()

set(ANDROID_PLATFORM android-24)
set(ANDROID_STL c++_shared)
include($ENV{ANDROID_NDK_HOME}/build/cmake/android.toolchain.cmake)

# BoringSSL includes CTest, which turns BUILD_TESTING on and then pulls in
# Google Benchmark. Benchmark's find_package(Threads) probes `-lrt`, which the
# NDK does not ship (librt is part of libc on Android), so a fresh configure
# aborts before the library is even built. The client never ships BoringSSL's
# tests or benchmarks; turning them off here keeps the cross-compile focused on
# what the app uses. A cached entry is set because CMakeLists' include(CTest)
# runs after the toolchain and its option() must see this value already set.
set(BUILD_TESTING OFF CACHE BOOL "Do not build dependency test suites for the Android client" FORCE)
