# PawnIO installer notice

`PawnIO_setup.exe` is the unmodified installer embedded by LibreHardwareMonitor v0.9.6.

- SHA-256: `A3A46226C5E2824F4CDD42BE0EECBABFC672C86F7889710F5AB1E6AD385B47A0`
- Authenticode signer verified during packaging: `namazso.eu`
- Source: <https://github.com/namazso/PawnIO>
- Installer release host: <https://github.com/namazso/PawnIO.Setup>
- Driver license: GPL-2.0-or-later with PawnIO's device-IO-control exception.

The normal AquaControl desktop process neither loads the driver nor elevates.
It offers an explicit Windows UAC launch of this reviewed installer only when a
user selects **Enable local CPU and fan sensors**. This PawnIO path is separate
from the optional AquaControl RPM broker, which is installed as a narrowly
scoped LocalSystem service only after its own user-selected UAC action. The
broker does not contain PawnIO or expose fan-control operations.
