use crate::telemetry::TelemetrySnapshot;

/// Encodes the five-byte frame established in the installed SmartMonitor app.
///
/// The protocol uses the low byte of the first value, the big-endian second
/// value, and XORs bytes 2.. with 0x02. It has no checksum.
pub fn encode_telemetry(first_raw: u16, second_raw: u16) -> [u8; 5] {
    [
        0x74,
        0x00,
        (first_raw as u8) ^ 0x02,
        ((second_raw >> 8) as u8) ^ 0x02,
        (second_raw as u8) ^ 0x02,
    ]
}

/// Encodes the 23-byte Temp-DISP-compatible telemetry dialect documented for
/// another `1A86:484A` product. This is a telemetry display frame, not a control
/// command. Missing metrics are sent as zero because the wire format has no
/// missing-value marker.
pub fn encode_temp_disp_telemetry(
    snapshot: &TelemetrySnapshot,
    temperature_override: Option<u16>,
    fan_override: Option<u16>,
) -> [u8; 23] {
    let cpu_temperature = temperature_override
        .map(|value| value as u8)
        .or_else(|| number_u8(snapshot.cpu_temperature_c));
    let cpu_fan_rpm = fan_override
        .map(|value| value.min(u16::MAX) as u16)
        .or_else(|| number_u16(snapshot.fan_rpm));
    let mut frame = [0u8; 23];
    frame[0] = 0x74;
    frame[1] = 1;
    frame[2] = cpu_temperature.unwrap_or(0);
    frame[3..5].copy_from_slice(&cpu_fan_rpm.unwrap_or(0).to_be_bytes());
    frame[5] = percent(snapshot.cpu_usage_pct).unwrap_or(0);
    frame[6..8].copy_from_slice(
        &number_u16(snapshot.cpu_frequency_mhz)
            .unwrap_or(0)
            .to_be_bytes(),
    );
    frame[8] = percent(snapshot.gpu_usage_pct.unwrap_or(0.0)).unwrap_or(0);
    frame[9..11].copy_from_slice(
        &number_u16(snapshot.gpu_frequency_mhz)
            .unwrap_or(0)
            .to_be_bytes(),
    );
    frame[11..15].copy_from_slice(
        &number_u32(snapshot.gpu_vram_used_mb)
            .unwrap_or(0)
            .to_be_bytes(),
    );
    frame[15..19].copy_from_slice(
        &number_u32(snapshot.gpu_vram_total_mb)
            .unwrap_or(0)
            .to_be_bytes(),
    );
    frame[19..21].copy_from_slice(&number_u16(snapshot.gpu_fan_rpm).unwrap_or(0).to_be_bytes());
    frame[21] = number_u8(snapshot.gpu_temperature_c).unwrap_or(0);
    frame[22] = percent(snapshot.memory_percent).unwrap_or(0);

    for byte in frame.iter_mut().skip(2) {
        *byte ^= 0x02;
    }
    frame
}

fn number_u8(value: Option<f64>) -> Option<u8> {
    value
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round().min(u8::MAX as f64) as u8)
}

fn number_u16(value: Option<f64>) -> Option<u16> {
    value
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round().min(u16::MAX as f64) as u16)
}

fn number_u32(value: Option<f64>) -> Option<u32> {
    value
        .filter(|value| value.is_finite() && *value >= 0.0)
        .map(|value| value.round().min(u32::MAX as f64) as u32)
}

fn percent(value: f64) -> Option<u8> {
    value
        .is_finite()
        .then(|| value.round().clamp(0.0, 100.0) as u8)
}
