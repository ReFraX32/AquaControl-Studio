use crate::protocol::encode_telemetry;
use anyhow::{anyhow, Context, Result};
use serialport::{
    available_ports, DataBits, FlowControl, Parity, SerialPort, SerialPortInfo, SerialPortType,
    StopBits,
};
use std::io::Write;
use std::time::Duration;

const PREFERRED_DEVICE: (u16, u16) = (0x1F3A, 0x0008);
const FALLBACK_DEVICE: (u16, u16) = (0x1A86, 0x484A);

pub fn list_ports() -> Result<Vec<SerialPortInfo>> {
    available_ports().context("could not enumerate serial ports")
}

pub fn select_supported_port(ports: &[SerialPortInfo]) -> Option<&SerialPortInfo> {
    ports
        .iter()
        .find(|port| matches_usb_id(port, PREFERRED_DEVICE))
        .or_else(|| {
            ports
                .iter()
                .find(|port| matches_usb_id(port, FALLBACK_DEVICE))
        })
}

pub fn usb_ids(port: &SerialPortInfo) -> Option<(u16, u16)> {
    match &port.port_type {
        SerialPortType::UsbPort(info) => Some((info.vid, info.pid)),
        _ => None,
    }
}

fn matches_usb_id(port: &SerialPortInfo, wanted: (u16, u16)) -> bool {
    usb_ids(port) == Some(wanted)
}

pub struct TelemetryTransport {
    explicit_port: Option<String>,
    port: Option<Box<dyn SerialPort>>,
    connected_name: Option<String>,
}

impl TelemetryTransport {
    pub fn new(explicit_port: Option<String>) -> Self {
        Self {
            explicit_port,
            port: None,
            connected_name: None,
        }
    }

    pub fn connected_name(&self) -> Option<&str> {
        self.connected_name.as_deref()
    }

    /// Check whether Windows lets this user open the selected device without
    /// writing a serial packet. This distinguishes an access/ownership problem
    /// from a protocol or telemetry problem.
    pub fn probe_access(&mut self) -> Result<String> {
        self.connect()?;
        let name = self
            .connected_name
            .clone()
            .unwrap_or_else(|| "serial controller".to_owned());
        self.port = None;
        self.connected_name = None;
        Ok(name)
    }

    pub fn send_telemetry(&mut self, first_raw: u16, second_raw: u16) -> Result<()> {
        self.send_frame(&encode_telemetry(first_raw, second_raw))
    }

    pub fn send_frame(&mut self, packet: &[u8]) -> Result<()> {
        if self.port.is_none() {
            self.connect()?;
        }
        let result = self
            .port
            .as_mut()
            .ok_or_else(|| anyhow!("serial port did not open"))
            .and_then(|port| {
                port.write_all(&packet)
                    .context("serial telemetry write failed")?;
                port.flush().context("serial flush failed")
            });
        if result.is_err() {
            self.port = None;
            self.connected_name = None;
        }
        result
    }

    fn connect(&mut self) -> Result<()> {
        let port_name = if let Some(name) = &self.explicit_port {
            name.clone()
        } else {
            let ports = list_ports()?;
            select_supported_port(&ports)
                .map(|port| port.port_name.clone())
                .ok_or_else(|| anyhow!("no supported SmartMonitor serial device was found"))?
        };

        let port = serialport::new(&port_name, 1_000_000)
            .data_bits(DataBits::Eight)
            .parity(Parity::None)
            .stop_bits(StopBits::One)
            .flow_control(FlowControl::None)
            .timeout(Duration::from_millis(250))
            .open()
            .map_err(|error| {
                if error.kind()
                    == serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied)
                {
                    anyhow!(
                        "could not open serial port {port_name}: Windows denied access. Close SmartMonitor LCD and any other monitor using this COM port, then retry. If it remains denied with no owner, this device's driver has a restrictive ACL; elevation is diagnostic only and is not required by the AquaControl manifest. Original error: {error}"
                    )
                } else {
                    anyhow!("could not open serial port {port_name}: {error}")
                }
            })?;

        self.connected_name = Some(port_name);
        self.port = Some(port);
        Ok(())
    }
}

pub fn describe_port(port: &SerialPortInfo) -> String {
    match usb_ids(port) {
        Some((vid, pid)) => format!("{} (VID:{vid:04X} PID:{pid:04X})", port.port_name),
        None => port.port_name.clone(),
    }
}
