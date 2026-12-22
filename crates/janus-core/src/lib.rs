use std::time::Instant;

use thiserror::Error;

pub mod mcp_bridge;
mod source;
pub mod time;
pub use source::{LiveSource, PlotSource, SessionKey};

pub type DeviceId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Rx,
    Tx,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TransportType {
    Serial,
    BleNative,
    BleAt,
    Tcp,
    Rtt,
    Mqtt,
    CsvReplay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceStatus {
    Connected,
    Disconnected,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub device_id: DeviceId,
    pub timestamp: Instant,
    pub channel: String,
    pub value: Option<f64>,
    pub raw: Vec<u8>,
    pub direction: Direction,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    pub id: String,
    pub name: Option<String>,
    pub transport: TransportType,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SerialPortInfo {
    pub port_name: String,
    pub manufacturer: Option<String>,
    pub product: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectParams {
    pub port_name: String,
    pub baud_rate: u32,
    pub data_bits: u8,
    pub parity: Parity,
    pub stop_bits: u8,
}

impl Default for ConnectParams {
    fn default() -> Self {
        Self {
            port_name: "COM1".to_owned(),
            baud_rate: 115_200,
            data_bits: 8,
            parity: Parity::None,
            stop_bits: 1,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Parity {
    #[default]
    None,
    Even,
    Odd,
}

#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("invalid configuration: {0}")]
    InvalidConfiguration(String),
    #[error("device {0} was not found")]
    DeviceNotFound(DeviceId),
    #[error("device {0} is already connected")]
    AlreadyConnected(DeviceId),
    #[error("device {0} is disconnected")]
    Disconnected(DeviceId),
    #[error("operation failed: {0}")]
    Operation(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_connect_params_are_115200_8n1() {
        let params = ConnectParams::default();

        assert_eq!(params.port_name, "COM1");
        assert_eq!(params.baud_rate, 115_200);
        assert_eq!(params.data_bits, 8);
        assert_eq!(params.parity, Parity::None);
        assert_eq!(params.stop_bits, 1);
    }

    #[test]
    fn transport_types_are_hashable_and_distinct() {
        use std::collections::HashSet;

        let kinds = [
            TransportType::Serial,
            TransportType::BleNative,
            TransportType::BleAt,
            TransportType::Tcp,
            TransportType::Mqtt,
            TransportType::CsvReplay,
        ];
        let unique: HashSet<_> = kinds.into_iter().collect();

        assert_eq!(unique.len(), kinds.len());
    }
}
