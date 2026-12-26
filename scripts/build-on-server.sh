#!/usr/bin/env bash
# Build DictaFlow for Windows or Linux. Runs inside the toolchain on the build machine (see
# build-server-setup.sh); release.sh starts it.
#
#   build-on-server.sh linux|windows <commit> <output folder>
set -euo pipefail

PLATFORM="$1" COMMIT="$2" OUT="$3"
cd "$(dirname "$0")/../src-tauri"

export DICTAFLOW_COMMIT="$COMMIT"
export CARGO_TARGET_DIR="/work/target-$PLATFORM" # kept between builds
# For any PC with AVX2 (2013 and later), not just the processor of the build machine.
# Named one by one, because ggml turns them all off when it builds for another system.
export GGML_NATIVE=OFF GGML_SSE42=ON GGML_AVX=ON GGML_AVX2=ON GGML_FMA=ON GGML_F16C=ON GGML_BMI2=ON

rm -rf "$OUT"
mkdir -p "$OUT"

case "$PLATFORM" in
  linux)
    BUNDLE="$CARGO_TARGET_DIR/release/bundle/appimage"
    rm -rf "$BUNDLE"
    # There is no FUSE here, so the packaging tools unpack themselves instead of mounting.
    APPIMAGE_EXTRACT_AND_RUN=1 cargo tauri build --bundles appimage -- --locked
    mv "$BUNDLE"/*.AppImage "$OUT/"
    ;;
  windows)
    TARGET=x86_64-pc-windows-gnu
    BUNDLE="$CARGO_TARGET_DIR/$TARGET/release/bundle/nsis"
    rm -rf "$BUNDLE"
    export CMAKE_TOOLCHAIN_FILE=/opt/mingw.cmake
    export CMAKE_PROJECT_INCLUDE="$PWD/../scripts/windows-compat.cmake"
    # GCC doesn't line up the stack for AVX on Windows, so its aligned moves can crash.
    # https://gcc.gnu.org/bugzilla/show_bug.cgi?id=54412
    UNALIGNED="-Wa,-muse-unaligned-vector-move"
    export CFLAGS_x86_64_pc_windows_gnu="$UNALIGNED -include $PWD/../scripts/windows-compat.h"
    export CXXFLAGS_x86_64_pc_windows_gnu="$UNALIGNED"
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc-posix
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-L native=/opt/mingw-static -L native=/opt/vulkan-windows/lib -C link-arg=-ladvapi32"
    export BINDGEN_EXTRA_CLANG_ARGS="--target=x86_64-w64-mingw32 --sysroot=/usr/x86_64-w64-mingw32 -I/usr/x86_64-w64-mingw32/include"
    cargo tauri build --target "$TARGET" --bundles nsis --config '{"bundle":{"resources":{
      "/opt/vulkan-windows/bin/vulkan-1.dll": "vulkan-1.dll",
      "/opt/vulkan-windows/LICENSE-Vulkan-Loader.txt": "LICENSE-Vulkan-Loader.txt"}}}' -- --locked
    grep -qx "GGML_AVX2:BOOL=ON" "$CARGO_TARGET_DIR/$TARGET"/release/build/whisper-rs-sys-*/out/build/CMakeCache.txt \
      || { echo "Whisper was built without AVX2 and would be very slow" >&2; exit 1; }
    # A DLL that neither Windows nor the installer has would keep the app from starting.
    EXE="$CARGO_TARGET_DIR/$TARGET/release/dictaflow.exe"
    if x86_64-w64-mingw32-objdump -p "$EXE" | grep -iE 'DLL Name: (lib|WebView2Loader)' | grep -vi WebView2Loader; then
      echo "the app needs a compiler DLL" >&2
      exit 1
    fi
    mv "$BUNDLE"/*-setup.exe "$OUT/"
    ;;
  *) echo "unknown platform $PLATFORM" >&2; exit 1 ;;
esac
ls -l "$OUT"
