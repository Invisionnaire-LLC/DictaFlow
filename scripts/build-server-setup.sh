#!/usr/bin/env bash
# Set up the Windows and Linux compilers on the build machine. Run once, as root, on it:
#
#   ssh <build machine> bash -s < scripts/build-server-setup.sh
#
# Other apps build on the same machine, so everything goes into DictaFlow's own folder: a small
# Ubuntu with its own packages, entered with /srv/dictaflow/enter. To undo it, delete the folder.
set -euo pipefail

BASE=/srv/dictaflow
ROOT="$BASE/toolchain"
RUST=1.95.0
TAURI_CLI=2.13.1
UBUNTU=ubuntu-base-24.04.5-base-amd64.tar.gz
UBUNTU_SHA256=e77b6f10c2590cef872b33ee9f635a0e3fd1f57fb074c0e52b5c7f56147a0c86

[[ "$(uname -sm)" == "Linux x86_64" && "$(id -u)" == 0 ]] || { echo "run this as root on the build machine" >&2; exit 1; }
[[ ! -e "$ROOT/ready" ]] || { echo "already set up"; exit 0; }
mkdir -p "$ROOT" "$BASE/work"

if [[ ! -e "$ROOT/etc/os-release" ]]; then
  curl -fsSLo "$BASE/$UBUNTU" "https://cdimage.ubuntu.com/ubuntu-base/releases/24.04/release/$UBUNTU"
  echo "$UBUNTU_SHA256  $BASE/$UBUNTU" | sha256sum -c -
  tar -xzf "$BASE/$UBUNTU" -C "$ROOT"
  rm "$BASE/$UBUNTU"
fi

# The mounts live in their own namespace, so they are gone when the command ends.
cat >"$BASE/enter" <<'ENTER'
#!/usr/bin/env bash
# Run a command inside DictaFlow's toolchain. /work is /srv/dictaflow/work.
exec unshare --mount --fork --pid --kill-child bash -c '
  set -e
  root=/srv/dictaflow/toolchain
  mount --make-rprivate /
  mount --rbind /dev "$root/dev"
  mount -t proc proc "$root/proc"
  mkdir -p "$root/work"
  mount --bind /srv/dictaflow/work "$root/work"
  cp -L /etc/resolv.conf "$root/etc/resolv.conf"
  chroot "$root" /usr/bin/env -i HOME=/root LANG=C.UTF-8 TERM=dumb \
    PATH=/root/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin "$@"
  exit "$?" # not exec: a virtual screen reports to its parent only if that is not process 1
' enter "$@"
ENTER
chmod +x "$BASE/enter"

printf '#!/bin/sh\nexit 101\n' >"$ROOT/usr/sbin/policy-rc.d" # packages must not start services
chmod +x "$ROOT/usr/sbin/policy-rc.d"

"$BASE/enter" env DEBIAN_FRONTEND=noninteractive bash -euo pipefail -c '
  sed -i "s/^Components:.*/Components: main universe/" /etc/apt/sources.list.d/ubuntu.sources
  apt-get update -q
  apt-get install -qy --no-install-recommends \
    build-essential cmake pkg-config clang libclang-dev lld llvm curl ca-certificates git file xz-utils \
    glslc libvulkan-dev spirv-headers \
    libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libasound2-dev libssl-dev \
    libxdo-dev patchelf desktop-file-utils xdg-utils \
    g++-mingw-w64-x86-64-posix mingw-w64-tools nsis \
    xvfb xauth dbus-x11 mesa-vulkan-drivers x11-utils xdotool
'

"$BASE/enter" bash -euo pipefail -c '
  curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain "$1" \
    --component clippy --target x86_64-pc-windows-gnu
  cargo install tauri-cli --version "$2" --locked
' setup "$RUST" "$TAURI_CLI"

# Vulkan for Windows: the headers, and the loader that finds the graphics driver. DictaFlow
# brings its own loader, because a PC without a graphics driver has none and the app would
# not start there.
"$BASE/enter" bash -euo pipefail -c '
  version="v$(dpkg-query -f "\${Version}" -W libvulkan-dev | cut -d- -f1 | sed "s/\.0$//")"
  sources=/opt/vulkan-src; out=/opt/vulkan-windows
  rm -rf "$sources" "$out"; mkdir -p "$sources" "$out"
  for name in Vulkan-Headers Vulkan-Loader; do
    git clone -q --depth 1 --branch "$version" "https://github.com/KhronosGroup/$name" "$sources/$name"
  done
  cat >/opt/mingw.cmake <<CMAKE
set(CMAKE_SYSTEM_NAME Windows)
set(CMAKE_SYSTEM_PROCESSOR x86_64)
set(CMAKE_C_COMPILER x86_64-w64-mingw32-gcc-posix)
set(CMAKE_CXX_COMPILER x86_64-w64-mingw32-g++-posix)
set(CMAKE_RC_COMPILER x86_64-w64-mingw32-windres)
set(CMAKE_ASM_COMPILER x86_64-w64-mingw32-gcc-posix)
set(CMAKE_FIND_ROOT_PATH /usr/x86_64-w64-mingw32 $out)
set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)
set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)
set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)
set(Vulkan_INCLUDE_DIR $out/include CACHE PATH "")
set(Vulkan_LIBRARY $out/lib/libvulkan.a CACHE FILEPATH "")
set(Vulkan_GLSLC_EXECUTABLE /usr/bin/glslc CACHE FILEPATH "")
CMAKE
  cmake -S "$sources/Vulkan-Headers" -B "$sources/headers" -DCMAKE_INSTALL_PREFIX="$out"
  cmake --install "$sources/headers"
  cmake -S "$sources/Vulkan-Loader" -B "$sources/loader" -DCMAKE_TOOLCHAIN_FILE=/opt/mingw.cmake \
    -DCMAKE_BUILD_TYPE=Release -DVULKAN_HEADERS_INSTALL_DIR="$out" -DBUILD_TESTS=OFF \
    -DCMAKE_SHARED_LINKER_FLAGS="-static -s"
  cmake --build "$sources/loader" -j "$(nproc)"
  mkdir -p "$out/lib" "$out/bin"
  cp "$(find "$sources/loader" -name "vulkan-1.dll" | head -1)" "$out/bin/"
  # whisper-rs asks for "vulkan" whenever it is not built on Windows itself.
  cp "$(find "$sources/loader" -name "libvulkan*.dll.a" | head -1)" "$out/lib/libvulkan.a"
  cp "$sources/Vulkan-Loader/LICENSE.txt" "$out/LICENSE-Vulkan-Loader.txt"
  # Only static copies here, so the app needs no compiler DLLs beside it.
  mkdir -p /opt/mingw-static
  for name in libstdc++.a libwinpthread.a; do
    cp "$(x86_64-w64-mingw32-g++-posix -print-file-name="$name")" /opt/mingw-static/
  done
  rm -rf "$sources"
'

touch "$ROOT/ready"
echo "READY"
