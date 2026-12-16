# AquaControl Studio

A clean-room, standard-user Windows dashboard and serial telemetry sender for compatible AIO cooler LCD controllers. AquaControl Studio sends live numeric telemetry (temperature and fan/pump RPM) to the controller firmware over USB serial.

> **Note:** The documented SmartMonitor serial protocol carries numeric telemetry only; custom host-to-LCD image, GIF, or framebuffer uploads are not supported by the controller protocol.

## Features

- **Live Cooling Dashboard & System Tray**: Runs quietly in the Windows system tray with a custom right-click popup showing live temperature, RPM, source toggles, and LCD streaming control. Closing the main window minimizes to the tray.
- **Hydro-Core Live Monitor**: Switch between **1 Core**, **CPU + GPU** (side-by-side), or **2 Large** (stacked CPU + GPU) visualizations.
- **Customizable Theme**: Live accent color picker with **8 persistent Saved Color slots**, optional **Rainbow** mode with adjustable speed, and one-click reset.
- **Bilingual UI (`EN` / `ES`)**: Defaults to English, automatically detects Spanish Windows locales, and remembers your choice.
- **Optional Per-User Startup**: Opt-in **Start with Windows** (`HKCU\...\Run` with `--tray`), never machine-wide and never elevated.
- **Dual Serial Profiles**: Supports the 5-byte SmartMonitor telemetry stream and the community-documented 23-byte Temp-DISP compatibility profile (1,000,000 baud, 8N1).
- **Flexible Telemetry Sources**: Reads from Windows/user-mode sensors, the bundled standard-user LibreHardwareMonitor sidecar, NVIDIA NVML, MSI Afterburner shared memory, and an optional loopback-only HWiNFO REST endpoint.
- **Optional Read-Only RPM Reader**: One-time-UAC Windows service (`AquaControlSensorBroker`) for systems where motherboard/CPU cooler RPM is restricted from standard users. Exposes `READ_RPM` only over a per-user ACL'd named pipe — no fan or pump control.

*Sensor availability varies by CPU, motherboard, firmware, and GPU driver. The RPM reader solves a Windows read-permission restriction on supported boards; it cannot create a tachometer signal if none is exposed.*

## Download & Run

Download the latest release from **GitHub Releases**:

- **Installer (recommended)**: `AquaControlStudio-Setup.exe` (per-user install under `%LocalAppData%\AquaControlStudio`, no admin required).
- **Portable ZIP**: `AquaControlStudio-win-x64.zip` — extract anywhere and run `AquaControlStudio.exe`.

Close the original SmartMonitor LCD app before starting AquaControl Studio, as only one application can hold the cooler's serial port at a time.

## Optional RPM Reader & Local CPU Sensors

- **RPM Reader**: Click **Install / Repair RPM Reader** in the app. Windows prompts once for UAC to install `AquaControlSensorBroker` under `%ProgramFiles%\AquaControlStudio\SensorBroker`. The dashboard itself always runs as a standard user (`asInvoker`). To remove it, click **Uninstall RPM Reader** in Advanced Settings.
  - To check status manually:
    ```powershell
    Get-Service AquaControlSensorBroker
    Get-Content "$env:ProgramData\AquaControlStudio\SensorBroker\setup-status.txt"
    ```
- **PawnIO (Optional)**: If your CPU temperature is unavailable without a kernel sensor driver, you can optionally launch the official signed PawnIO installer from the app. PawnIO is **not** bundled in this repository or in release packages. See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

## Building from Source

Requirements:
- Rust stable (MSVC toolchain) + Windows SDK
- .NET 8 SDK
- Optional: Inno Setup 6 (for building `AquaControlStudio-Setup.exe`)

From this directory:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
```

This builds `AquaControlStudio.exe`, publishes the self-contained `sensor-agent` and `sensor-broker` win-x64 executables, copies the broker setup script, and produces:
- `target\release\AquaControlStudio.exe`
- `dist\AquaControlStudio-win-x64.zip`

## Security Model

- **Standard-user UI**: `app.manifest` specifies `asInvoker`; no admin manifest, no UAC registry edits, no elevated scheduled tasks.
- **Per-user startup**: Opt-in `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` only.
- **Least-privilege RPM broker**: Optional, explicit UAC install, per-user SID pipe ACL, `READ_RPM` command only.
- **No bundled kernel drivers**: PawnIO is an optional, user-initiated external installer.
- **Loopback-only HWiNFO**: Rejects non-loopback URLs and credentials.

## License & Third-Party Notices

Licensed under the [MIT License](LICENSE). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for third-party licenses (including LibreHardwareMonitor under MPL-2.0) and [ARCHITECTURE.md](ARCHITECTURE.md) for the component and IPC map.
