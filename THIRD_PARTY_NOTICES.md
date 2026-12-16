# Third-Party Notices

AquaControl Studio is licensed under the MIT License (`LICENSE`). It uses or interacts with the following third-party open-source and external software:

## Bundled in Release Packages

### LibreHardwareMonitor (`LibreHardwareMonitorLib`)
- **Used in:** `sensor-agent` (`aio-lcd-sensor.exe`) and `sensor-broker` (`aio-lcd-sensor-broker.exe`)
- **License:** Mozilla Public License 2.0 (MPL-2.0)
- **Source:** <https://github.com/LibreHardwareMonitor/LibreHardwareMonitor>
- **Notes:** Published as unmodified separate sidecar/broker executables. Under MPL-2.0, the source code of LibreHardwareMonitor is available at the upstream repository above.

### Rust & .NET Dependencies
- Rust crates listed in `Cargo.toml` / `Cargo.lock` (MIT / Apache-2.0 / BSD-style licenses, including `eframe`, `egui`, `serialport`, `sysinfo`, `reqwest`, `serde`, `toml`, `tray-icon`, `windows`).
- .NET 8 Runtime (MIT License, Microsoft Corporation), published self-contained with the sensor sidecars.

## Optional External Software (Not Bundled)

The following tools are **not** bundled with AquaControl Studio. Users may install them separately from their official websites if needed for additional sensors:

- **PawnIO** (<https://pawnio.eu/> / <https://github.com/namazso/PawnIO>) — GPL-2.0-or-later with device-IO-control exception. Downloaded/installed only if the user explicitly requests it.
- **HWiNFO** (<https://www.hwinfo.com/>) — Optional local loopback REST API feed.
- **MSI Afterburner** (<https://www.msi.com/Landing/afterburner/graphics-cards>) — Optional read-only shared-memory CPU temperature feed.
