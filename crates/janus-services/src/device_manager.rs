//! Device lifecycle: transport + protocol wiring (Task 4.3).
//!
//! [`DeviceManager`] owns one transport per connected device, decodes received
//! bytes with the bound protocol and returns the results to the caller as
//! [`DeviceEvent`]s. It never touches GPUI and never publishes events on its
//! own: `AppService` pumps it and turns these events into [`crate::AppEvent`]s.

use std::{collections::HashMap, sync::mpsc::Receiver};

const PACKET_BUDGET: usize = 32;
type Subscriptions = (Receiver<DataPacket>, Receiver<TransportEvent>);

fn subscribe_and_start(transport: &mut impl Transport) -> Result<Subscriptions, Error> {
    // The reader can publish its first packet before open() returns.
    let receivers = (transport.subscribe(), transport.subscribe_events());
    transport
        .open()
        .map_err(|error| Error::Operation(error.to_string()))?;
    Ok(receivers)
}

use janus_core::{ConnectParams, DeviceId, Direction, Error, SerialPortInfo};
use janus_protocols::PlainTextProtocol;
use janus_transports::{
    DataPacket, SerialConfig, SerialTransport, TcpTransport, Transport, TransportEvent,
};

/// Result produced by a device while it is connected.
#[derive(Clone, Debug, PartialEq)]
pub enum DeviceEvent {
    Packet(DataPacket),
    Text { line: String, direction: Direction },
    Disconnected { reason: String },
    Error(Error),
}

trait ManagedTransport: Transport + Send {
    fn counters(&self) -> (u64, u64);
    fn shutdown(mut self: Box<Self>) {
        let _ = self.close();
    }
    fn submit(&mut self, data: &[u8]) -> Result<(), janus_transports::TransportError> {
        self.send(data)
    }
    fn request_stop(&mut self) -> bool {
        false
    }
}
impl ManagedTransport for SerialTransport {
    fn counters(&self) -> (u64, u64) {
        self.stats()
    }
}
impl ManagedTransport for TcpTransport {
    fn counters(&self) -> (u64, u64) {
        self.stats()
    }
}

/// State of one connected device.
struct DeviceHandle {
    transport: Box<dyn ManagedTransport>,
    protocol: PlainTextProtocol,
    packets: std::sync::mpsc::Receiver<DataPacket>,
    transport_events: Receiver<TransportEvent>,
    terminal: Vec<DeviceEvent>,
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
        let transport = SerialTransport::new(SerialConfig {
            port_name: params.port_name.clone(),
            baud_rate: params.baud_rate,
            data_bits: params.data_bits,
            parity: params.parity,
            stop_bits: params.stop_bits,
        });
        self.start(device_id, transport)
    }

    /// Initial TCP preview accepts explicit loopback endpoints only.
    pub fn connect_tcp(
        &mut self,
        device_id: DeviceId,
        addr: std::net::SocketAddr,
    ) -> Result<(), Error> {
        let transport =
            TcpTransport::new(addr).map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
        self.start(device_id, transport)
    }

    fn start(
        &mut self,
        device_id: DeviceId,
        mut transport: impl ManagedTransport + 'static,
    ) -> Result<(), Error> {
        if self.devices.contains_key(&device_id) {
            return Err(Error::AlreadyConnected(device_id));
        }

        let (packets, transport_events) = subscribe_and_start(&mut transport)?;
        self.devices.insert(
            device_id,
            DeviceHandle {
                transport: Box::new(transport),
                protocol: PlainTextProtocol::default(),
                packets,
                transport_events,
                terminal: Vec::new(),
            },
        );
        Ok(())
    }

    pub(crate) fn request_stop(&mut self, id: DeviceId) -> bool {
        self.devices
            .get_mut(&id)
            .is_some_and(|h| h.transport.request_stop())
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
            .submit(data)
            .map_err(|error| Error::Operation(error.to_string()))
    }

    /// Limit per-port work so one busy device cannot starve the others.
    ///
    /// A device whose reader hit end of life is closed here and yields
    /// `Disconnected`; pending partial text is flushed first so the terminal
    /// never loses the last line.
    pub fn drain(&mut self, device_id: DeviceId) -> Vec<DeviceEvent> {
        let Some(handle) = self.devices.get_mut(&device_id) else {
            return Vec::new();
        };
        // Observe terminal signals BEFORE draining. L0 sends them after the last
        // data packet. Serial read errors also end the reader even if L0 sends
        // no explicit disconnect. Defer both signals until earlier packets drain.
        if handle.terminal.is_empty() {
            let mut reason = None;
            for event in handle.transport_events.try_iter().take(8) {
                match event {
                    TransportEvent::Open => {}
                    TransportEvent::Disconnected { reason: why } => reason = Some(why),
                    TransportEvent::Error(error) => {
                        reason.get_or_insert_with(|| error.to_string());
                        handle
                            .terminal
                            .push(DeviceEvent::Error(Error::Operation(error.to_string())));
                    }
                }
            }
            if let Some(reason) = reason {
                handle.terminal.push(DeviceEvent::Disconnected { reason });
            }
        }
        let (mut out, count) = Self::drain_packets(handle);
        if !handle.terminal.is_empty() && count < PACKET_BUDGET {
            Self::flush(handle, &mut out);
            let mut terminal = std::mem::take(&mut handle.terminal);
            // A worker can both publish its failure and return it from join.
            // Suppress only that echo, never a distinct teardown failure.
            if let Err(error) = self.disconnect(device_id) {
                let close = DeviceEvent::Error(error);
                if !terminal.contains(&close) {
                    out.push(close);
                }
            }
            out.append(&mut terminal);
        }
        out
    }

    fn drain_packets(handle: &mut DeviceHandle) -> (Vec<DeviceEvent>, usize) {
        let mut out = Vec::new();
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
        (out, count)
    }

    fn flush(handle: &mut DeviceHandle, out: &mut Vec<DeviceEvent>) {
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
    }

    /// Join the reader first. A synchronous user close drains at most one
    /// budget and reports any discarded tail rather than hanging the UI.
    pub(crate) fn close_with_tail(&mut self, id: DeviceId) -> Result<Vec<DeviceEvent>, Error> {
        let mut handle = self.devices.remove(&id).ok_or(Error::DeviceNotFound(id))?;
        handle
            .transport
            .close()
            .map_err(|e| Error::Operation(e.to_string()))?;
        let (mut events, _) = Self::drain_packets(&mut handle);
        if handle.packets.try_recv().is_ok() {
            events.push(DeviceEvent::Error(Error::Operation(
                "device close: pending packets discarded after 32-packet budget".into(),
            )));
        } else {
            Self::flush(&mut handle, &mut events);
        }
        Ok(events)
    }

    /// Disconnects every device, used when the service shuts down.
    pub fn disconnect_all(&mut self) {
        // No remaining consumer at shutdown. GATT teardown can finish on
        // the existing worker instead of serializing BLE timeouts on the caller.
        for (_, handle) in self.devices.drain() {
            handle.transport.shutdown();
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
            .map(|handle| handle.transport.counters())
    }
}

#[cfg(feature = "ble-native")]
mod ble {
    use super::*;
    use janus_transports::ble::{BleBackend, BleConfig, BleTransport, Path};
    impl<B: BleBackend> ManagedTransport for BleTransport<B> {
        fn counters(&self) -> (u64, u64) {
            self.stats()
        }
        fn submit(&mut self, data: &[u8]) -> Result<(), janus_transports::TransportError> {
            // Completion is published by L0 as TX or terminal error.
            self.begin_send(data).map(drop)
        }
        fn shutdown(self: Box<Self>) {
            (*self).abandon();
        }
        fn request_stop(&mut self) -> bool {
            self.request_close();
            true
        }
    }
    /// A successful subscription not yet registered with an AppService.
    pub struct PreparedBle {
        handle: Option<DeviceHandle>,
        pub(crate) paths: [Path; 2],
        pub(crate) started: std::time::Instant,
    }
    impl PreparedBle {
        pub(crate) fn open<B: BleBackend>(
            backend: B,
            cfg: BleConfig<B::Id>,
        ) -> Result<Self, Error> {
            let started = std::time::Instant::now();
            let paths = [cfg.rx, cfg.tx];
            let mut transport = BleTransport::new(backend, cfg);
            let (packets, transport_events) = subscribe_and_start(&mut transport)?;
            Ok(Self {
                started,
                paths,
                handle: Some(DeviceHandle {
                    transport: Box::new(transport),
                    protocol: PlainTextProtocol::default(),
                    packets,
                    transport_events,
                    terminal: Vec::new(),
                }),
            })
        }
    }
    impl Drop for PreparedBle {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                handle.transport.shutdown();
            }
        }
    }
    impl DeviceManager {
        pub(crate) fn attach_ble(&mut self, id: DeviceId, mut ready: PreparedBle) {
            self.devices.insert(
                id,
                ready.handle.take().expect("consumed only on attachment"),
            );
        }
    }
}
#[cfg(feature = "ble-native")]
pub use ble::PreparedBle;

#[cfg(test)]
mod tests {
    use super::*;
    use janus_transports::TransportError;
    use std::{sync::mpsc, time::Instant};

    fn packet(payload: &[u8]) -> DataPacket {
        DataPacket {
            timestamp: Instant::now(),
            direction: Direction::Rx,
            payload: payload.to_vec(),
        }
    }

    #[derive(Default)]
    struct EarlyReader(std::cell::RefCell<Option<mpsc::Sender<DataPacket>>>);
    impl Transport for EarlyReader {
        fn open(&mut self) -> Result<(), TransportError> {
            if let Some(sender) = &*self.0.borrow() {
                sender.send(packet(b"first")).unwrap();
            }
            Ok(())
        }
        fn subscribe(&self) -> Receiver<DataPacket> {
            let (tx, rx) = mpsc::channel();
            self.0.replace(Some(tx));
            rx
        }
        fn subscribe_events(&self) -> Receiver<TransportEvent> {
            mpsc::channel().1
        }
        fn close(&mut self) -> Result<(), TransportError> {
            Err(TransportError::Operation("close failed".into()))
        }
        fn send(&mut self, _: &[u8]) -> Result<(), TransportError> {
            unreachable!()
        }
    }

    impl ManagedTransport for EarlyReader {
        fn counters(&self) -> (u64, u64) {
            (0, 0)
        }
    }

    #[test]
    fn distinct_close_error_does_not_suppress_read_failure_or_tail() {
        let (mut manager, tx, events) = fixture();
        manager.devices.get_mut(&1).unwrap().transport = Box::<EarlyReader>::default();
        tx.send(packet(b"tail")).unwrap();
        events
            .send(TransportEvent::Error(TransportError::Operation(
                "read failed".into(),
            )))
            .unwrap();
        let batch = manager.drain(1);
        assert!(
            matches!(&batch[..],[DeviceEvent::Packet(_),DeviceEvent::Text{line,..},DeviceEvent::Error(a),DeviceEvent::Error(b),DeviceEvent::Disconnected{..}] if line=="tail" && a.to_string().contains("close failed") && b.to_string().contains("read failed"))
        );
        assert!(manager.drain(1).is_empty());
    }

    #[test]
    fn capture_packet_published_inside_open() {
        let (rx, _) = subscribe_and_start(&mut EarlyReader::default()).unwrap();
        assert_eq!(rx.try_recv().unwrap().payload, b"first");
    }

    fn fixture() -> (
        DeviceManager,
        mpsc::Sender<DataPacket>,
        mpsc::Sender<TransportEvent>,
    ) {
        let (tx, packets) = mpsc::channel();
        let (events, transport_events) = mpsc::channel();
        let mut manager = DeviceManager::new();
        manager.devices.insert(
            1,
            DeviceHandle {
                transport: Box::new(SerialTransport::new(SerialConfig::default())),
                packets,
                transport_events,
                protocol: PlainTextProtocol::default(),
                terminal: vec![],
            },
        );
        (manager, tx, events)
    }

    #[test]
    fn end_of_reader_waits_for_queued_packets_then_flushes_once() {
        let (mut manager, tx, events) = fixture();
        for _ in 0..PACKET_BUDGET {
            tx.send(packet(b"x\n")).unwrap();
        }
        tx.send(packet(b"last")).unwrap();
        events
            .send(TransportEvent::Error(TransportError::Operation(
                "read".into(),
            )))
            .unwrap();
        let first = manager.drain(1);
        assert_eq!(
            first
                .iter()
                .filter(|e| matches!(e, DeviceEvent::Packet(_)))
                .count(),
            PACKET_BUDGET
        );
        assert!(manager.is_connected(1));
        let last = manager.drain(1);
        assert!(
            matches!(&last[..],[DeviceEvent::Packet(_), DeviceEvent::Text{line,..},DeviceEvent::Error(_),DeviceEvent::Disconnected{..}] if line=="last")
        );
        assert!(!manager.is_connected(1));
        assert!(manager.drain(1).is_empty());
    }

    #[test]
    fn user_close_reports_an_over_budget_tail() {
        let (mut manager, tx, _) = fixture();
        for _ in 0..=PACKET_BUDGET {
            tx.send(packet(b"x\n")).unwrap();
        }
        let events = manager.close_with_tail(1).unwrap();
        assert!(matches!(events.last(), Some(DeviceEvent::Error(_))));
        assert!(!manager.is_connected(1));
    }
}
