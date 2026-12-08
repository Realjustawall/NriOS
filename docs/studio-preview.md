# NriOS Studio developer preview

This is a test build, not a finished production OS or an installer. It includes
tracked source files, a mixed C/C++ sample, the platform's Studio executable,
and 4 MiB development firmware images for ESP32-C3 and ESP32-C6. The binaries
are unsigned. The ESP images are for emulator verification here. Do not write
them to physical boards without checking exact compatibility and backing up
existing data. Nothing in this package flashes a board automatically.

## Start

1. Extract the entire ZIP into a writable directory; keep the executable next
   to the source files. Start `nrios-studio` on Linux or `nrios-studio.exe` on
   Windows. Linux needs a desktop session with working X11 or Wayland and OpenGL.
2. In **Code editor**, open `examples/studio-preview/nrios-project.json` and
   select ESP32-C3 or ESP32-C6. **Build app** compiles the sample to an `.nra`
   package, not a firmware image. Clang and LLD must be available to build native
   apps on these targets; the toolchain is not bundled.
3. For an offline compatibility preview, under **Device & applications →
   First-install preview**, inspect the default image with the matching target.
   This validates bytes from disk and does not connect to or alter a board.
4. To run on a simulator, use an Espressif QEMU build that supports the target.
   Make a **copy** of the image, start a local QEMU UART session as documented
   in README, then connect Studio via **Local QEMU**. **Build & install** installs
   the sample in the emulator’s application slots without replacing system
   firmware. See the app and its allocation in **Resources & storage**.

For the read-only CLI, use these commands from the extracted directory:

```text
nrios-studio --workspace-root
nrios-studio --plan-install 1 build/nrios-esp32c3.bin
nrios-studio --build-project 1 examples/studio-preview/nrios-project.json
```

On Windows use `./nrios-studio.exe` in PowerShell instead of `nrios-studio`.
If only source is available, build Studio with `cargo build --locked --release
-p nrios-studio` on your platform, using the project's Rust version and system
linker. See README for the separate firmware and SDK toolchains.

The build manifest lists the source commit and SHA-256 files. Checksums
detect damage, not publisher identity. The developer tests cover native
multifile building for 11 current targets in simulators, source-project
transfer, reported allocations, and revision-bound boot recovery on C3/C6.
They do not certify physical boards, every processor named in the design
specification, a Windows runtime, or a displayed UI on a desktop that was
not tested. Consult `docs/spec-coverage.md` before using this preview.

## Rebuild the preview archive

Build both ESP32 images using `tools/build-firmware.sh` and
`tools/build-c6.sh`. Commit the intended source revision first, then build
the Studio binary at that revision. From the repository directory:

```sh
cargo build --locked --release -p nrios-studio
python3 tools/package-studio-preview.py --platform linux-x64 \
  --executable target/release/nrios-studio --output /tmp/NriOS-Studio-Linux-x64.zip
python3 tests/smoke_studio_preview.py /tmp/NriOS-Studio-Linux-x64.zip
```

For Windows, build for `x86_64-pc-windows-gnu` with MinGW-w64 and use
`--platform windows-x64 --executable target/x86_64-pc-windows-gnu/release/nrios-studio.exe`.
The packager uses only tracked source, the selected executable and the two
named firmware images. It refuses to overwrite an existing archive.
