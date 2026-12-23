//! Local-only simulator ownership lives with AppService. Never a device connection.
use super::*;
use crate::modbus_simulator::{Simulator, SimulatorConfig, SimulatorStats, Table, Value};
use std::net::SocketAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModbusSimulatorStatus {
    pub config: SimulatorConfig,
    pub endpoint: SocketAddr,
    pub stats: SimulatorStats,
}

fn error(e: std::io::Error) -> Error {
    Error::Operation(e.to_string())
}
impl AppService {
    pub fn modbus_simulator_start(
        &mut self,
        config: SimulatorConfig,
    ) -> Result<ModbusSimulatorStatus, Error> {
        if self.mode != ServiceMode::Hardware || self.modbus_simulator.is_some() {
            return Err(Error::Operation(
                "Modbus simulator is unavailable or already started".into(),
            ));
        }
        self.modbus_simulator = Some(Simulator::start(config).map_err(error)?);
        self.modbus_simulator_status()
            .ok_or_else(|| Error::Operation("Modbus simulator unavailable".into()))
    }
    pub fn modbus_simulator_status(&self) -> Option<ModbusSimulatorStatus> {
        let sim = self.modbus_simulator.as_ref()?;
        Some(ModbusSimulatorStatus {
            config: sim.config().clone(),
            endpoint: sim.endpoint(),
            stats: sim.stats(),
        })
    }
    pub fn modbus_simulator_stop(&mut self) -> Result<(), Error> {
        let Some(mut simulator) = self.modbus_simulator.take() else {
            return Err(Error::Operation("Modbus simulator not started".into()));
        };
        simulator.stop().map_err(error)
    }
    pub fn modbus_simulator_page(
        &self,
        table: Table,
        start: u16,
        count: u16,
    ) -> Result<Vec<Value>, Error> {
        self.modbus_simulator
            .as_ref()
            .ok_or_else(|| Error::Operation("Modbus simulator not started".into()))?
            .page(table, start, count)
            .map_err(error)
    }
    pub fn modbus_simulator_set_local(
        &mut self,
        table: Table,
        address: u16,
        value: Value,
    ) -> Result<(), Error> {
        self.modbus_simulator
            .as_ref()
            .ok_or_else(|| Error::Operation("Modbus simulator not started".into()))?
            .set_local(table, address, value)
            .map_err(error)
    }
}
