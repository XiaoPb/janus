//! Device lifecycle: transport + protocol wiring (Task 4.3).
//!
//! [`DeviceManager`] owns one transport per connected device, decodes received
//! bytes with the bound protocol and returns the results to the caller as
//! [`DeviceEvent`]s. It never touches GPUI and never publishes events on its
//! own: `AppService` pumps it and turns these events into [`crate::AppEvent`]s.

use std::collections::HashMap;

use janus_core::{ConnectParams, DeviceId, Direction, Error, SerialPortInfo};
use janus_protocols::PlainTextProtocol;
use janus_transports::{DataPacket, SerialConfig, SerialTransport, Transport, TransportEvent};

/// Result produced by a device while it is connected.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceEvent {
    Packet(DataPacket),
    Text { line: String, direction: Direction },
    Disconnected { reason: String },
    Error(Error),
}

/// State of one connected device.
struct DeviceHandle {
    transport: SerialTransport,
    protocol: PlainTextProtocol,
    packets: std::sync::mpsc::Receiver<DataPacket>,
    transport_events: std::sync::mpsc::Receiver<TransportEvent>,
}

/// Owns every connected device and the transports behind them.
#[derive(Default)]
pub struct DeviceManager {
    devices: HashMap<DeviceId, DeviceHandle>,
}

impl DeviceManager {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enumerates serial ports visible to the operating system.
    pub fn scan_serial(&self) -> Result<Vec<SerialPortInfo>, Error> {
        janus_transports::list_serial_ports()
            .map(|ports| {
                ports
                    .into_iter()
                    .map(|port| SerialPortInfo {
                        port_name: port.port_name,
                        manufacturer: port.manufacturer,
                        product: port.product,
                    })
                    .collect()
            })
            .map_err(|error| Error::Operation(error.to_string()))
    }

    /// Opens a real serial port and decodes its bytes as text lines.
    pub fn connect(&mut self, device_id: DeviceId, params: &ConnectParams) -> Result<(), Error> {
        if self.devices.contains_key(&device_id) {
            return Err(Error::AlreadyConnected(device_id));
        }

        let mut transport = SerialTransport::new(SerialConfig {
            port_name: params.port_name.clone(),
            baud_rate: params.baud_rate,
            data_bits: params.data_bits,
            parity: params.parity,
            stop_bits: params.stop_bits,
        });
        transport
            .open()
            .map_err(|error| Error::Operation(error.to_string()))?;

        let packets = transport.subscribe();
        let transport_events = transport.subscribe_events();
        self.devices.insert(
            device_id,
            DeviceHandle {
                transport,
                protocol: PlainTextProtocol::default(),
                packets,
                transport_events,
            },
        );
        Ok(())
    }

    pub fn disconnect(&mut self, device_id: DeviceId) -> Result<(), Error> {
        let mut handle = self
            .devices
            .remove(&device_id)
            .ok_or(Error::DeviceNotFound(device_id))?;
        handle
            .transport
            .close()
            .map_err(|error| Error::Operation(error.to_string()))
    }

    pub fn is_connected(&self, device_id: DeviceId) -> bool {
        self.devices.contains_key(&device_id)
    }

    /// Writes bytes to the device.
    pub fn send(&mut self, device_id: DeviceId, data: &[u8]) -> Result<(), Error> {
        let handle = self
            .devices
            .get_mut(&device_id)
            .ok_or(Error::Disconnected(device_id))?;
        handle
            .transport
            .send(data)
            .map_err(|error| Error::Operation(error.to_string()))
    }

    /// Limit per-port work so one busy device cannot starve the others.
    ///
    /// A device whose reader hit end of life is closed here and yields
    /// `Disconnected`; pending partial text is flushed first so the terminal
    /// never loses the last line.
    pub fn drain(&mut self, device_id: DeviceId) -> Vec<DeviceEvent> {
        let mut gone = false;
        let mut out = {
            let Some(handle) = self.devices.get_mut(&device_id) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            const PACKET_BUDGET: usize = 32;
            let mut count = 0;
            for packet in handle.packets.try_iter().take(PACKET_BUDGET) {
                match packet.direction {
                    Direction::Tx => out.push(DeviceEvent::Text {
                        line: String::from_utf8_lossy(&packet.payload).into_owned(),
                        direction: Direction::Tx,
                    }),
                    Direction::Rx => {
                        let lines = handle.protocol.feed(&packet.payload);
                        out.extend(lines.into_iter().map(|line| DeviceEvent::Text {
                            line: line.text,
                            direction: Direction::Rx,
                        }));
                    }
                }
                count += 1;
                out.push(DeviceEvent::Packet(packet));
            }
            // Never race a disconnect past data queued for the next pump.
            if count == PACKET_BUDGET {
                return out;
            }

            let mut reason = None;
            while let Ok(event) = handle.transport_events.try_recv() {
                match event {
                    TransportEvent::Open => {}
                    TransportEvent::Disconnected { reason: why } => reason = Some(why),
                    TransportEvent::Error(error) => {
                        out.push(DeviceEvent::Error(Error::Operation(error.to_string())));
                    }
                }
            }
            if let Some(reason) = reason {
                out.extend(
                    handle
                        .protocol
                        .flush()
                        .into_iter()
                        .map(|line| DeviceEvent::Text {
                            line: line.text,
                            direction: Direction::Rx,
                        }),
                );
                out.push(DeviceEvent::Disconnected { reason });
                gone = true;
            }
            out
        };

        if gone {
            // Closing the transport joins the reader thread; it has already
            // stopped, so this does not block the caller for long.
            if let Err(error) = self.disconnect(device_id) {
                out.push(DeviceEvent::Error(error));
            }
        }
        out
    }

    /// Disconnects every device, used when the service shuts down.
    pub fn disconnect_all(&mut self) {
        let ids = self.connected_ids();
        for id in ids {
            let _ = self.disconnect(id);
        }
    }

    pub fn connected_ids(&self) -> Vec<DeviceId> {
        let mut ids: Vec<DeviceId> = self.devices.keys().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// Received/sent byte counters for one device.
    pub fn stats(&self, device_id: DeviceId) -> Option<(u64, u64)> {
        self.devices
            .get(&device_id)
            .map(|handle| handle.transport.stats())
    }
}
