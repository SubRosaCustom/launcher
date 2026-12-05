# SRCLauncher

[![ci](https://github.com/SubRosaCustom/launcher/actions/workflows/ci.yml/badge.svg)](https://github.com/SubRosaCustom/launcher/actions/workflows/ci.yml)
[![release](https://github.com/SubRosaCustom/launcher/actions/workflows/release.yml/badge.svg)](https://github.com/SubRosaCustom/launcher/actions/workflows/release.yml)

Downloads the latest GitHub release for your platfrom from SubRosaCustom/client_releases and loads it into the game

The launcher binary can also self-update from `SubRosaCustom/launcher` GitHub releases when the updater public key is baked in at build time through `SRC_LAUNCHER_UPDATER_PUBKEY`.

## Installation

1. Open the latest release in `SubRosaCustom/launcher`.
2. Download the file for your platform.
3. Install or run it:
   Windows: use `srclauncher_<version>_x64-setup.exe` or `srclauncher_<version>_x64_en-US.msi`
   Linux: use `srclauncher_<version>_amd64.AppImage`
4. Launch SRCLauncher.
5. If Sub Rosa is not detected automatically, set the executable path in Settings.

Notes:
- Linux `AppImage` may need `chmod +x srclauncher_<version>_amd64.AppImage` before first run
- `.deb` and `.rpm` releases are optional package formats; `AppImage` is the simplest Linux path
- Launcher updates come from `SubRosaCustom/launcher`
- Client DLL/SO updates come from `SubRosaCustom/client_releases`

Launcher release requirements:
- publish releases in `SubRosaCustom/launcher`
- attach signed Tauri updater artifacts and `latest.json`
- provide `TAURI_SIGNING_PRIVATE_KEY` during release builds
- provide `SRC_LAUNCHER_UPDATER_PUBKEY` during launcher builds

## Crash monitoring

While a game started from SRC Launcher is running, the tray menu shows
**Crash monitoring active**. Closing the launcher window offers to hide it
and keep monitoring, or quit the launcher. **Hide to tray after launch**
can hide the window automatically. Open the launcher again from the tray
or its shortcut.

The launcher waits for the game process it started. If the game exits with an
error, it opens the newest report the client wrote to its crashlogs folder
during that session. If the client wrote none, the launcher saves the process
exit status in its local crashlogs folder and shows that report instead. A
hidden launcher exits after the game ends and any crash report window closes.

The client writes its own text report and minidump (`crash_*.txt` and
`crash_*.dmp`) from inside the crashing process. The launcher runs no collector
and contains no native crash code. "Save as zip" bundles one session's files
(report, minidump, recovery record) into a `.zip` beside them. A minidump holds
process memory, so share the zip only with people you trust. Linux needs a
desktop tray host for the tray icon.

Client releases that use Discord Social SDK must publish
`discord_partner_sdk.dll` on Windows and `libdiscord_partner_sdk.so` on
Linux alongside the client binaries and the SDK notices. The launcher
downloads the matching library into the versioned client cache. The client
checks its SHA-256 before loading it. Older releases remain downloadable
without a separate SDK asset.

## Development

- Install deps: `npm ci`
- Frontend build: `npm run build`
- Rust checks: `cargo check --manifest-path src-tauri/Cargo.toml`
- Rust tests: `cargo test --manifest-path src-tauri/Cargo.toml`

### Game environment variables

Open Settings → Launch settings → Game environment variables. Enter one `NAME=value` per line and save. The values apply to the game process and override inherited values. They are stored as plain text in launcher settings. `LD_PRELOAD` is reserved for SRC injection.

For NVIDIA PRIME render offload on Linux, a common configuration is:

```text
__NV_PRIME_RENDER_OFFLOAD=1
__GLX_VENDOR_LIBRARY_NAME=nvidia
```

The launcher does not execute shell commands or expand variables in these values.
