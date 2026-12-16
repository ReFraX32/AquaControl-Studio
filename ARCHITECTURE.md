# AquaControl Studio architecture

Updated: 2026-12-01

## Product behavior

AquaControl Studio is a standard-user Windows desktop/tray application that periodically sends a small telemetry packet over the cooler's serial controller. The five-byte protocol does not carry pixels. The AIO firmware renders its own LCD screen from telemetry fields; no custom image upload path has been established.

The desktop app can show richer telemetry and a software layout preview. That preview is local UI rendering and is not sent as a framebuffer to the cooler.

## Components

| Component | Source | Responsibility |
| --- | --- | --- |
| Desktop UI, tray and render preview | `src/gui.rs`, `src/render.rs`, `src/i18n.rs` | Water-themed dashboard, English/Spanish localization with OS detection and remembered user choice, tray/close behavior, user controls, telemetry refresh, local layout preview and serial updates. |
| Settings and layout schema | `src/config.rs`, `layout.toml` | User-editable language preference, canvas, widgets, wire profile, interval, fan source, overrides and HWiNFO endpoint. |
| Serial protocol | `src/protocol.rs` | Encodes the documented five-byte SmartMonitor frame and optional separately sourced Temp-DISP profile. |
| Serial transport | `src/transport.rs` | Port discovery, serial configuration, connection/reconnection and writes. |
| Telemetry aggregation | `src/telemetry.rs` | CPU/GPU/memory metrics and available user-mode sensor sources. |
| Standard-user sensor sidecar | `sensor-agent/`, `src/sensor_bridge.rs` | Bundled self-contained LibreHardwareMonitor sidecar; launched hidden and queried locally by the app. |
| Optional privileged RPM broker client | `src/sensor_broker.rs` | Requests read-only tachometer data through a bounded local named-pipe call; launches explicit UAC setup/uninstall actions. |
| Optional privileged RPM broker service | `sensor-broker/` | LocalSystem service that reads CPU-cooler/motherboard RPM and exposes only `READ_RPM` to the installing user's SID. |
| Optional PawnIO setup | `src/sensor_setup.rs`, `third_party/PawnIO/` | Verified vendor installer flow for supported local CPU/fan sensors; separate from the RPM broker. |
| Current-user startup | `src/startup.rs` | Opt-in HKCU Run registration with `--tray`; no machine-wide startup setting. |
| Release packaging | `scripts/package-release.ps1` | Builds Rust binaries, publishes sidecars/broker, copies installer materials and validates PawnIO hash/signature. |

## Data flow

1. `gui.rs` periodically asks telemetry code for a snapshot.
2. Telemetry combines standard-user sources: Windows/system metrics, optional local HWiNFO REST, optional read-only Afterburner shared memory, NVML where available, and the bundled LHM sidecar.
3. CPU-cooler RPM can come from matching local sensors or the optional broker. GPU fan RPM is a separate metric and is never substituted when CPU-cooler source is selected.
4. The user chooses the LCD RPM source (`cpu-cooler` or `gpu`). A manual override, when enabled, takes precedence.
5. The LCD sender requires a numeric CPU temperature. It encodes the selected fan reading; if that selected fan reading is unavailable, the five-byte wire field uses numeric zero. The dashboard still shows the reading as unavailable (`--`) and explains the fallback.
6. The serial transport sends the frame at the configured interval. Repeated telemetry is the only identified way the application keeps the firmware-driven display active.

For this inspected PC, direct standard-user access to ASUS AIC2 COM was denied (`0x80070005`). The installed broker successfully returned live ASUS AIC2 RPM, with recent reads around 1,566–1,582 RPM. Hardware and readings vary by system.

## RPM broker contract and safety boundary

- Windows service name: `AquaControlSensorBroker`
- Display name: `AquaControl Read-only RPM Broker`
- Installed binary: `%ProgramFiles%\AquaControlStudio\SensorBroker\aio-lcd-sensor-broker.exe`
- Startup: Automatic, LocalSystem (only after user chooses setup and accepts UAC)
- Pipe: `\\.\pipe\AquaControl.SensorBroker.v1`
- Request: one UTF-8 line, `READ_RPM` followed by newline
- Response: one JSON line with nullable `fan_rpm`, nullable `fan_rpm_source`, and `status`; example: `{"fan_rpm":1566,"fan_rpm_source":"ASUS AIC2 RPM","status":"ASUS AIC2 RPM available"}`
- Pipe ACL: protected DACL allows the installing user's SID, SYSTEM, and Builtin Administrators. Keep the user SID explicit; do not broaden access.
- Service accepts no other hardware operation. In particular it has no fan-control API. It waits for a client request and reads sensors on demand; it does not scan while disconnected.
- Setup status: `%ProgramData%\AquaControlStudio\SensorBroker\setup-status.txt`
- Install and uninstall are explicit separate UAC actions. The installer uses PowerShell `New-Service`; preserve this, because a previous `sc.exe create` implementation failed with exit code 1639.

The broker is optional. If not installed/running or if the firmware/vendor service exposes no tachometer, the UI should report the failure and keep the display frame behavior safe. Never represent zero as a measured RPM in the UI.

## Build/package

From `D:\Downloads\SmartLCD\aio-lcd-rs`:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-release.ps1
```

The complete release output is under `target\release`. The packaging script builds Rust GUI/CLI binaries, publishes the `sensor-agent` and `sensor-broker` .NET programs self-contained for win-x64, copies the broker setup script and PawnIO installer, and verifies the latter's expected SHA-256 and Authenticode signature. `cargo build --release --bins` alone does not produce a complete distributable package.

The app manifest is `app.manifest` and requests `asInvoker`. Do not add a `requireAdministrator` execution level.

## Known limits / next steps

- CPU temperature is not universally available. `sysinfo` does not provide a reliable package-temperature source on Windows; this host has required the bundled local sensor bridge/PawnIO path and still depends on exposed hardware/firmware readings.
- The privileged broker is deliberately RPM-only. It does not proxy CPU temperature or general LibreHardwareMonitor data.
- AMD GPU telemetry support depends on available Windows/NVML-like provider; NVIDIA is supported by the optional NVML feature. Do not claim equal vendor coverage without hardware verification.
- LCD custom images, animation, brightness and rotation remain unimplemented because the analyzed serial protocol contains no corresponding commands or pixel payload.
- A serial write succeeding only means Windows accepted the bytes; the protocol has no device acknowledgement. Physical LCD confirmation is a user/hardware observation.

