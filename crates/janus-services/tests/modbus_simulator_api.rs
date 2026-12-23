//! AppService lifecycle for the independent local simulator; never a hardware device.
use janus_services::{
    AppService, ModbusSimulatorConfig, ModbusSimulatorTable, ModbusSimulatorValue,
};
use std::{
    io::{Read, Write},
    net::TcpStream,
    time::Duration,
};

#[test]
fn local_simulator_requires_explicit_start_stop_and_blocks_restart() {
    let mut app = AppService::new();
    assert!(app.modbus_simulator_status().is_none());
    let started = app
        .modbus_simulator_start(ModbusSimulatorConfig::default())
        .unwrap();
    assert!(started.stats.running);
    assert!(started.endpoint.ip().is_loopback());
    assert!(!started.config.allow_writes);
    assert!(!app.idle_for_restart());
    assert!(
        app.modbus_simulator_start(ModbusSimulatorConfig::default())
            .is_err()
    );
    app.modbus_simulator_set_local(
        ModbusSimulatorTable::HoldingRegisters,
        2,
        ModbusSimulatorValue::Register(0x8001),
    )
    .unwrap();
    assert_eq!(
        app.modbus_simulator_page(ModbusSimulatorTable::HoldingRegisters, 2, 1)
            .unwrap(),
        vec![ModbusSimulatorValue::Register(0x8001)]
    );
    let mut peer = TcpStream::connect(started.endpoint).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    peer.write_all(&[0, 1, 0, 0, 0, 6, 1, 3, 0, 2, 0, 1])
        .unwrap();
    let mut read = [0; 11];
    peer.read_exact(&mut read).unwrap();
    assert_eq!(read, [0, 1, 0, 0, 0, 5, 1, 3, 2, 0x80, 1]);
    peer.write_all(&[0, 2, 0, 0, 0, 6, 1, 6, 0, 2, 0, 7])
        .unwrap();
    let mut denied = [0; 9];
    peer.read_exact(&mut denied).unwrap();
    assert_eq!(denied, [0, 2, 0, 0, 0, 3, 1, 0x86, 1]);
    assert_eq!(
        app.modbus_simulator_page(ModbusSimulatorTable::HoldingRegisters, 2, 1)
            .unwrap(),
        vec![ModbusSimulatorValue::Register(0x8001)]
    );
    app.modbus_simulator_stop().unwrap();
    assert!(app.modbus_simulator_status().is_none());
    assert!(app.idle_for_restart());
    let mut byte = [0];
    match peer.read(&mut byte) {
        Ok(0) => {}
        Err(e)
            if e.kind() == std::io::ErrorKind::ConnectionReset
                || e.kind() == std::io::ErrorKind::ConnectionAborted => {}
        other => panic!("simulator peer not closed: {other:?}"),
    }
    assert!(
        app.modbus_simulator_page(ModbusSimulatorTable::Coils, 0, 1)
            .is_err()
    );
}
