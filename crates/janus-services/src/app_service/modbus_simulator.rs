//! Local-only simulator ownership lives with AppService. Never a device connection.
use super::*;
use crate::modbus_simulator::{Simulator, SimulatorConfig, SimulatorStats, Table, Value};
use std::{
    net::SocketAddr,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModbusSimulatorStatus {
    pub config: SimulatorConfig,
    pub endpoint: SocketAddr,
    pub stats: SimulatorStats,
    pub owned: bool,
    pub generation: u64,
}

/// A fresh capability for exactly one managed simulator generation.
/// Dropping the last handle, expiring, cancelling or revoking disables the
/// worker independently of the UI pump. The service holds only a weak lease.
#[derive(Clone)]
pub struct ModbusSimulatorOwner(Arc<OwnerState>);

struct OwnerState {
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    revoked: AtomicBool,
    claimed: AtomicBool,
}

impl OwnerState {
    fn active(&self) -> bool {
        !self.revoked.load(Ordering::Acquire)
            && !self.cancel.load(Ordering::Acquire)
            && Instant::now() < self.deadline
    }
}

impl ModbusSimulatorOwner {
    pub fn new(cancel: Arc<AtomicBool>, deadline: Instant) -> Self {
        Self(Arc::new(OwnerState {
            cancel,
            deadline,
            revoked: AtomicBool::new(false),
            claimed: AtomicBool::new(false),
        }))
    }

    pub fn revoke(&self) {
        self.0.revoked.store(true, Ordering::Release);
    }
}

pub(super) struct SimulatorOwnerLease(Weak<OwnerState>);
impl SimulatorOwnerLease {
    fn active(&self) -> bool {
        self.0.upgrade().is_some_and(|state| state.active())
    }

    fn belongs_to(&self, owner: &ModbusSimulatorOwner) -> bool {
        Weak::ptr_eq(&self.0, &Arc::downgrade(&owner.0))
    }
}

fn unavailable() -> Error {
    Error::Operation("Modbus simulator unavailable or not owned".into())
}

fn error(e: std::io::Error) -> Error {
    Error::Operation(e.to_string())
}
impl AppService {
    pub fn modbus_simulator_start(
        &mut self,
        config: SimulatorConfig,
    ) -> Result<ModbusSimulatorStatus, Error> {
        self.reap_owned_modbus_simulator();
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
            owned: self.modbus_simulator_owner.is_some(),
            generation: sim.generation(),
        })
    }
    pub fn modbus_simulator_stop(&mut self) -> Result<(), Error> {
        if let Some(lease) = self.modbus_simulator_owner.take()
            && let Some(owner) = lease.0.upgrade()
        {
            owner.revoked.store(true, Ordering::Release);
        }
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

    /// Check the exact local generation captured by a rendered action;
    /// neither endpoint equality nor identical settings are sufficient.
    fn check_sim_generation(&self, generation: u64) -> Result<(), Error> {
        if self
            .modbus_simulator
            .as_ref()
            .is_some_and(|sim| sim.generation() == generation)
        {
            Ok(())
        } else {
            Err(unavailable())
        }
    }

    pub fn modbus_simulator_stop_for(&mut self, generation: u64) -> Result<(), Error> {
        self.check_sim_generation(generation)?;
        self.modbus_simulator_stop()
    }

    pub fn modbus_simulator_set_local_for(
        &mut self,
        generation: u64,
        table: Table,
        address: u16,
        value: Value,
    ) -> Result<(), Error> {
        self.check_sim_generation(generation)?;
        self.modbus_simulator_set_local(table, address, value)
    }

    pub fn modbus_simulator_set_network_writes_for(
        &mut self,
        generation: u64,
        allow: bool,
    ) -> Result<(), Error> {
        self.check_sim_generation(generation)?;
        self.modbus_simulator_set_network_writes(allow)
    }

    /// Only routed from a local UI action or immediate isolated fixture;
    /// managed start can never enable it.
    pub fn modbus_simulator_set_network_writes(&mut self, allow: bool) -> Result<(), Error> {
        if self
            .modbus_simulator_owner
            .as_ref()
            .is_some_and(|lease| !lease.active())
        {
            return Err(unavailable());
        }
        let sim = self.modbus_simulator.as_mut().ok_or_else(unavailable)?;
        if !sim.stats().running {
            return Err(unavailable());
        }
        sim.set_network_writes(allow);
        Ok(())
    }

    pub fn owned_modbus_simulator_start(
        &mut self,
        owner: &ModbusSimulatorOwner,
        config: SimulatorConfig,
    ) -> Result<ModbusSimulatorStatus, Error> {
        self.reap_owned_modbus_simulator();
        if self.mode != ServiceMode::Hardware
            || self.modbus_simulator.is_some()
            || config.allow_writes
            || !owner.0.active()
            || owner.0.claimed.swap(true, Ordering::AcqRel)
        {
            return Err(unavailable());
        }
        let weak = Arc::downgrade(&owner.0);
        let worker_weak = weak.clone();
        self.modbus_simulator = Some(
            Simulator::start_guarded(config, move || {
                worker_weak.upgrade().is_some_and(|state| state.active())
            })
            .map_err(error)?,
        );
        self.modbus_simulator_owner = Some(SimulatorOwnerLease(weak));
        match self.owned_modbus_simulator_status(owner) {
            Ok(status) if status.stats.running => Ok(status),
            _ => {
                self.retire_modbus_simulator(owner);
                Err(unavailable())
            }
        }
    }

    fn check_sim_owner(&self, owner: &ModbusSimulatorOwner) -> Result<(), Error> {
        if self
            .modbus_simulator_owner
            .as_ref()
            .is_some_and(|lease| lease.belongs_to(owner) && lease.active())
        {
            Ok(())
        } else {
            Err(unavailable())
        }
    }

    pub fn owned_modbus_simulator_status(
        &self,
        owner: &ModbusSimulatorOwner,
    ) -> Result<ModbusSimulatorStatus, Error> {
        self.check_sim_owner(owner)?;
        self.modbus_simulator_status().ok_or_else(unavailable)
    }

    pub fn owned_modbus_simulator_page(
        &self,
        owner: &ModbusSimulatorOwner,
        table: Table,
        start: u16,
        count: u16,
    ) -> Result<Vec<Value>, Error> {
        self.check_sim_owner(owner)?;
        self.modbus_simulator_page(table, start, count)
    }

    pub fn owned_modbus_simulator_set_local(
        &mut self,
        owner: &ModbusSimulatorOwner,
        table: Table,
        address: u16,
        value: Value,
    ) -> Result<(), Error> {
        self.check_sim_owner(owner)?;
        self.modbus_simulator
            .as_ref()
            .filter(|sim| sim.stats().running)
            .ok_or_else(unavailable)?
            .set_local_guarded(table, address, value, || owner.0.active())
            .map_err(error)
    }

    pub fn owned_modbus_simulator_stop(
        &mut self,
        owner: &ModbusSimulatorOwner,
    ) -> Result<(), Error> {
        self.check_sim_owner(owner)?;
        self.modbus_simulator_stop()
    }

    /// Cleanup is exact owner, even if already revoked/expired.
    pub fn retire_modbus_simulator(&mut self, owner: &ModbusSimulatorOwner) {
        owner.revoke();
        if self
            .modbus_simulator_owner
            .as_ref()
            .is_some_and(|lease| lease.belongs_to(owner))
        {
            let _ = self.modbus_simulator_stop();
        }
    }

    pub(super) fn reap_owned_modbus_simulator(&mut self) -> bool {
        if self
            .modbus_simulator_owner
            .as_ref()
            .is_some_and(|lease| !lease.active())
        {
            let _ = self.modbus_simulator_stop();
            true
        } else {
            false
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpStream,
        thread,
        time::Duration,
    };

    fn owner() -> ModbusSimulatorOwner {
        ModbusSimulatorOwner::new(
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(20),
        )
    }

    #[test]
    fn owned_simulator_exact_generation_and_no_adoption() {
        let mut app = AppService::new();
        let a = owner();
        let b = owner();
        app.modbus_simulator_start(SimulatorConfig::default())
            .unwrap();
        assert!(app.owned_modbus_simulator_status(&a).is_err());
        assert!(
            app.owned_modbus_simulator_start(&a, SimulatorConfig::default())
                .is_err()
        );
        app.retire_modbus_simulator(&b);
        assert!(app.modbus_simulator_status().is_some());
        app.modbus_simulator_stop().unwrap();

        let c = owner();
        let status = app
            .owned_modbus_simulator_start(&c, SimulatorConfig::default())
            .unwrap();
        assert!(status.owned);
        assert!(!status.config.allow_writes);
        assert!(app.owned_modbus_simulator_status(&a).is_err());
        assert!(
            app.owned_modbus_simulator_set_local(&a, Table::Coils, 0, Value::Bit(true))
                .is_err()
        );
        assert!(app.owned_modbus_simulator_stop(&a).is_err());
        app.retire_modbus_simulator(&a);
        assert_eq!(
            app.owned_modbus_simulator_page(&c, Table::Coils, 0, 1)
                .unwrap(),
            vec![Value::Bit(false)]
        );
        app.owned_modbus_simulator_set_local(&c, Table::Coils, 0, Value::Bit(true))
            .unwrap();
        assert_eq!(
            app.owned_modbus_simulator_page(&c, Table::Coils, 0, 1)
                .unwrap(),
            vec![Value::Bit(true)]
        );
        app.owned_modbus_simulator_stop(&c).unwrap();
        assert!(
            app.owned_modbus_simulator_start(&c, SimulatorConfig::default())
                .is_err()
        );

        let d = owner();
        assert!(
            app.owned_modbus_simulator_start(
                &d,
                SimulatorConfig {
                    allow_writes: true,
                    ..Default::default()
                }
            )
            .is_err()
        );
        let d2 = owner();
        assert!(
            app.owned_modbus_simulator_start(
                &d2,
                SimulatorConfig {
                    bind: "0.0.0.0:0".parse().unwrap(),
                    ..Default::default()
                }
            )
            .is_err()
        );
        assert!(app.modbus_simulator_status().is_none());
    }

    #[test]
    fn owned_simulator_real_loopback_local_gate_and_revoked_worker_without_pump() {
        let mut app = AppService::new();
        let a = owner();
        let status = app
            .owned_modbus_simulator_start(&a, SimulatorConfig::default())
            .unwrap();
        let mut peer = TcpStream::connect(status.endpoint).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut exchange = |pdu: &[u8; 5]| {
            let mut request = vec![0, 1, 0, 0, 0, 6, 1];
            request.extend_from_slice(pdu);
            peer.write_all(&request).unwrap();
            let mut header = [0; 7];
            peer.read_exact(&mut header).unwrap();
            assert_eq!(&header[..4], &[0, 1, 0, 0]);
            let mut answer = vec![0; usize::from(u16::from_be_bytes([header[4], header[5]])) - 1];
            peer.read_exact(&mut answer).unwrap();
            answer
        };
        assert_eq!(exchange(&[6, 0, 0, 0, 42]), [0x86, 1]);
        app.modbus_simulator_set_network_writes(true).unwrap();
        assert_eq!(exchange(&[6, 0, 0, 0, 42]), [6, 0, 0, 0, 42]);
        app.modbus_simulator_set_network_writes(false).unwrap();
        assert_eq!(exchange(&[6, 0, 0, 0, 43]), [0x86, 1]);
        assert_eq!(
            app.owned_modbus_simulator_page(&a, Table::HoldingRegisters, 0, 1)
                .unwrap(),
            vec![Value::Register(42)]
        );
        a.revoke();
        assert!(app.owned_modbus_simulator_status(&a).is_err());
        let until = Instant::now() + Duration::from_secs(3);
        while app.modbus_simulator_status().unwrap().stats.running {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(app.reap_owned_modbus_simulator());
        assert!(app.modbus_simulator_status().is_none());
    }

    #[test]
    fn owned_simulator_drop_cancel_and_expired_do_not_leave_listener() {
        let mut app = AppService::new();
        let expired = ModbusSimulatorOwner::new(Arc::new(AtomicBool::new(false)), Instant::now());
        assert!(
            app.owned_modbus_simulator_start(&expired, SimulatorConfig::default())
                .is_err()
        );
        for cancel_not_drop in [true, false] {
            let cancel = Arc::new(AtomicBool::new(false));
            let a =
                ModbusSimulatorOwner::new(cancel.clone(), Instant::now() + Duration::from_secs(10));
            app.owned_modbus_simulator_start(&a, SimulatorConfig::default())
                .unwrap();
            let a = Some(a);
            let _keep = if cancel_not_drop {
                cancel.store(true, Ordering::Release);
                a
            } else {
                drop(a);
                None
            };
            let until = Instant::now() + Duration::from_secs(3);
            while app.modbus_simulator_status().unwrap().stats.running {
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            }
            assert!(app.reap_owned_modbus_simulator());
            assert!(app.modbus_simulator_status().is_none());
        }
    }
    #[test]
    fn same_endpoint_restart_rejects_stale_local_actions() {
        let mut app = AppService::new();
        let a = owner();
        let old = app
            .owned_modbus_simulator_start(&a, SimulatorConfig::default())
            .unwrap();
        app.modbus_simulator_stop_for(old.generation).unwrap();
        let config = SimulatorConfig {
            bind: old.endpoint,
            ..Default::default()
        };
        let b = owner();
        let new = app.owned_modbus_simulator_start(&b, config).unwrap();
        assert_eq!(old.endpoint, new.endpoint);
        assert_ne!(old.generation, new.generation);
        assert!(app.modbus_simulator_stop_for(old.generation).is_err());
        assert!(
            app.modbus_simulator_set_network_writes_for(old.generation, true)
                .is_err()
        );
        assert!(
            app.modbus_simulator_set_local_for(old.generation, Table::Coils, 0, Value::Bit(true))
                .is_err()
        );
        assert!(
            !app.owned_modbus_simulator_status(&b)
                .unwrap()
                .config
                .allow_writes
        );
        assert_eq!(
            app.owned_modbus_simulator_page(&b, Table::Coils, 0, 1)
                .unwrap(),
            vec![Value::Bit(false)]
        );
        app.modbus_simulator_set_local_for(new.generation, Table::Coils, 0, Value::Bit(true))
            .unwrap();
        app.modbus_simulator_set_network_writes_for(new.generation, true)
            .unwrap();
        assert!(
            app.owned_modbus_simulator_status(&b)
                .unwrap()
                .config
                .allow_writes
        );
        app.modbus_simulator_stop_for(new.generation).unwrap();
        assert!(app.modbus_simulator_status().is_none());
    }
}
