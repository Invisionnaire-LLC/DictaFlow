# Building for Windows

Releases are built on our own Linux machine, never on GitHub, and need no Windows PC:

- `scripts/build-server-setup.sh` sets up the compilers once.
- `scripts/build-on-server.sh windows` makes the installer.
- `scripts/smoke-wine.sh` installs, starts and uninstalls it in Wine.
- `scripts/release.sh` runs all of it, together with the Mac and Linux builds.

The app uses Vulkan, so Whisper runs on any graphics card with a current driver (NVIDIA, AMD or
Intel). The installer includes the Vulkan loader and WebView2's small setup program.

## On a Windows PC

For working on the app itself, on 64-bit Windows 10 or 11. In PowerShell as administrator:

```powershell
winget install --id Rustlang.Rustup -e
winget install --id Microsoft.VisualStudio.2022.BuildTools -e `
  --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
winget install --id Kitware.CMake -e
winget install --id LLVM.LLVM -e
winget install --id KhronosGroup.VulkanSDK -e
```

Reopen the terminal, set `LIBCLANG_PATH` to `C:\Program Files\LLVM\bin`, then:

```powershell
git clone https://github.com/Invisionnaire-LLC/DictaFlow.git
cd DictaFlow\src-tauri
cargo run
```

The Whisper model (about 1.5 GB) is not in the installer. The app downloads it the first time it opens.
