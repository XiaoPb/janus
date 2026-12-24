//! Persistence for local MCP settings and approved token verifiers.
use super::{Direct, LocalAuth, Permissions};
use janus_tools::mcp_local_auth::{MAX_CLIENTS, TrustRecord};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

const FILE: &str = "mcp-resident-v1.json";
const LIMIT: u64 = 32 * 1024;
pub(super) const SCHEMA_VERSION: u8 = 2;
static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Snapshot {
    #[serde(default)]
    pub schema_version: u8,
    pub enabled: bool,
    pub permissions: Permissions,
    pub clients: Vec<Client>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Client {
    pub record: TrustRecord,
    pub direct: u32,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            enabled: false,
            permissions: Permissions::default(),
            clients: Vec::new(),
        }
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

impl Snapshot {
    pub fn auth(&self) -> io::Result<LocalAuth> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(invalid());
        }
        let allowed = Direct::ALL
            .iter()
            .fold(0, |mask, direct| mask | direct.bit());
        if self.clients.len() > MAX_CLIENTS || self.clients.iter().any(|c| c.direct & !allowed != 0)
        {
            return Err(invalid());
        }
        LocalAuth::from_records(
            self.clients.iter().map(|c| c.record.clone()).collect(),
            Instant::now(),
        )
        .ok_or_else(invalid)
    }

    pub fn read(root: &Path) -> io::Result<Self> {
        let path = root.join(FILE);
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() && meta.len() <= LIMIT => {}
            Ok(_) => return Err(invalid()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        }
        let mut bytes = Vec::new();
        File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid());
        }
        let mut result: Self = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if matches!(result.schema_version, 0 | 1) {
            // The original persisted mask was a u16. Do not accept a larger
            // legacy value now that deserialization can represent new bits.
            if result.clients.iter().any(|client| client.direct > 0xffff) {
                return Err(invalid());
            }
            // The old schema-zero all-bits value was valid. Preserve its
            // historical migration (only first 14 scopes were defined).
            if result.schema_version == 0 {
                result.permissions.udp = false;
                result.permissions.modbus_read = false;
                for client in &mut result.clients {
                    client.direct &= 0x3fff;
                }
            }
            // A prior snapshot never grants either new capability, even if
            // a newer field appears in a manipulated old version document.
            result.permissions.modbus_write = false;
            result.permissions.modbus_simulator = false;
            result.schema_version = SCHEMA_VERSION;
        }
        result.auth()?;
        Ok(result)
    }
}

pub(super) struct Store {
    root: PathBuf,
    _lock: File,
}

impl Store {
    pub fn open(root: PathBuf) -> io::Result<(Self, Snapshot)> {
        fs::create_dir_all(&root)?;
        let lock_path = root.join("mcp-resident.lock");
        if fs::symlink_metadata(&lock_path).is_ok_and(|m| !m.is_file()) {
            return Err(invalid());
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(io::Error::from)?;
        let data = Snapshot::read(&root)?;
        Ok((Self { root, _lock: lock }, data))
    }

    pub fn write(&self, snapshot: &Snapshot) -> io::Result<()> {
        snapshot.auth()?;
        let bytes = serde_json::to_vec(snapshot).map_err(|_| invalid())?;
        if bytes.len() as u64 > LIMIT {
            return Err(invalid());
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let (temporary, mut file) = loop {
            let path = self.root.join(format!(
                ".{FILE}.{}.{}.tmp",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            ));
            match opts.open(&path) {
                Ok(file) => break (path, file),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let result = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        let result = result.and_then(|_| fs::rename(&temporary, self.root.join(FILE)));
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_tools::mcp_local_auth::Decision;

    #[test]
    fn same_token_and_policy_survive_reload_pause_and_exact_revocation() {
        let root = tempfile::tempdir().unwrap();
        assert!(!Snapshot::read(root.path()).unwrap().enabled);
        let (store, mut snapshot) = Store::open(root.path().to_path_buf()).unwrap();
        assert!(Store::open(root.path().to_path_buf()).is_err());
        snapshot.enabled = true;
        snapshot.permissions.connections = true;
        snapshot.permissions.send = false;
        let mut auth = snapshot.auth().unwrap();
        let now = Instant::now();
        let mut fixtures = Vec::new();
        for direct in [Direct::Uart.bit(), Direct::Ble.bit()] {
            let (id, token) = auth.issue(now).unwrap();
            let header = format!("Bearer {}", token.expose());
            assert_eq!(auth.authorize(&header, now), Decision::FirstUse(id));
            assert!(auth.approve(id, now));
            let record = auth.records().find(|r| r.id() == id).unwrap().clone();
            snapshot.clients.push(Client { record, direct });
            fixtures.push((id, header));
        }
        store.write(&snapshot).unwrap();
        let bytes = fs::read(root.path().join(FILE)).unwrap();
        assert!(
            fixtures
                .iter()
                .all(|(_, header)| !bytes.windows(64).any(|w| w == &header.as_bytes()[7..]))
        );
        drop(store);
        let (store, mut restored) = Store::open(root.path().to_path_buf()).unwrap();
        assert!(restored.enabled && restored.permissions.connections && !restored.permissions.send);
        assert_eq!(restored.clients[0].direct, Direct::Uart.bit());
        assert_eq!(restored.clients[1].direct, Direct::Ble.bit());
        assert_eq!(
            restored.auth().unwrap().authorize(&fixtures[0].1, now),
            Decision::Trusted(fixtures[0].0)
        );
        restored.enabled = false;
        restored.clients.retain(|c| c.record.id() != fixtures[0].0);
        store.write(&restored).unwrap();
        drop(store);
        let restored = Snapshot::read(root.path()).unwrap();
        assert!(!restored.enabled);
        let mut auth = restored.auth().unwrap();
        assert_eq!(auth.authorize(&fixtures[0].1, now), Decision::Denied);
        assert_eq!(
            auth.authorize(&fixtures[1].1, now),
            Decision::Trusted(fixtures[1].0)
        );
    }

    #[test]
    fn legacy_all_bits_cannot_enable_new_transport_grants() {
        let root = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut auth = LocalAuth::default();
        let (id, token) = auth.issue(now).unwrap();
        assert_eq!(
            auth.authorize(&format!("Bearer {}", token.expose()), now),
            Decision::FirstUse(id)
        );
        assert!(auth.approve(id, now));
        let record = auth.records().next().unwrap();
        let old = serde_json::json!({
            "enabled":true,
            "permissions":{"receive":true,"send":true,"serial_lines":true,"connections":true},
            "clients":[{"record":record,"direct":65535}]
        });
        fs::write(root.path().join(FILE), serde_json::to_vec(&old).unwrap()).unwrap();
        let migrated = Snapshot::read(root.path()).unwrap();
        assert_eq!(migrated.schema_version, SCHEMA_VERSION);
        assert_eq!(migrated.clients[0].direct, 0x3fff);
        assert!(!migrated.permissions.udp && !migrated.permissions.modbus_read);
        assert!(!migrated.permissions.modbus_write && !migrated.permissions.modbus_simulator);
    }

    #[test]
    fn schema_one_retains_prior_bits_but_cannot_grant_write_or_simulator() {
        let root = tempfile::tempdir().unwrap();
        let now = Instant::now();
        let mut auth = LocalAuth::default();
        let (id, token) = auth.issue(now).unwrap();
        let header = format!("Bearer {}", token.expose());
        assert_eq!(auth.authorize(&header, now), Decision::FirstUse(id));
        assert!(auth.approve(id, now));
        let record = auth.records().next().unwrap();
        let path = root.path().join(FILE);
        let mut old = serde_json::json!({
            "schema_version":1,
            "enabled":true,
            "permissions":{"receive":true,"send":true,"serial_lines":true,"connections":true,
                "udp":true,"modbus_read":true,"modbus_write":true,"modbus_simulator":true},
            "clients":[{"record":record,"direct":65535}]
        });
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let (store, mut migrated) = Store::open(root.path().to_path_buf()).unwrap();
        assert_eq!(migrated.schema_version, SCHEMA_VERSION);
        assert!(migrated.permissions.udp && migrated.permissions.modbus_read);
        assert!(!migrated.permissions.modbus_write && !migrated.permissions.modbus_simulator);
        assert_eq!(migrated.clients[0].direct, 0xffff);
        assert_eq!(
            migrated.auth().unwrap().authorize(&header, now),
            Decision::Trusted(id)
        );
        // A deliberate new-version grant can persist independently.
        migrated.permissions.modbus_write = true;
        migrated.clients[0].direct |= Direct::ModbusWrite.bit();
        store.write(&migrated).unwrap();
        drop(store);
        let restored = Snapshot::read(root.path()).unwrap();
        assert!(restored.permissions.modbus_write);
        assert!(!restored.permissions.modbus_simulator);
        assert_ne!(restored.clients[0].direct & Direct::ModbusWrite.bit(), 0);
        assert_eq!(
            restored.clients[0].direct & Direct::ModbusSimulator.bit(),
            0
        );
        // Both earlier versions had a u16 on disk: out-of-range values fail
        // closed rather than accidentally introducing new grants via migration.
        for version in [0, 1] {
            old["schema_version"] = version.into();
            old["clients"][0]["direct"] = (0xffff | Direct::ModbusWrite.bit()).into();
            fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
            assert!(Snapshot::read(root.path()).is_err());
        }
    }

    #[test]
    fn damaged_store_is_not_overwritten_or_loaded() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(FILE);
        fs::write(&path, b"{broken").unwrap();
        assert!(Snapshot::read(root.path()).is_err());
        assert!(Store::open(root.path().to_path_buf()).is_err());
        assert_eq!(fs::read(path).unwrap(), b"{broken");
    }
}
