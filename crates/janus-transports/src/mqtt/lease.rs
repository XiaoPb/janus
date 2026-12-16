use parking_lot::Mutex;
use std::{
    collections::{HashMap, hash_map::Entry},
    io,
    sync::LazyLock,
};

struct Owners {
    recovery: bool,
    count: usize,
}

static CLIENT_IDS: LazyLock<Mutex<HashMap<String, Owners>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Excludes potentially destructive duplicate CONNECTs for a recoverable client.
/// Exact IDs are process-wide: host aliases cannot defeat exclusion, at the
/// cost of disallowing that ID even on distinct brokers while recovery is enabled.
pub(super) struct ClientIdLease(String);

impl ClientIdLease {
    pub(super) fn acquire(id: &str, recovery: bool) -> io::Result<Self> {
        match CLIENT_IDS.lock().entry(id.to_owned()) {
            Entry::Vacant(entry) => {
                entry.insert(Owners { recovery, count: 1 });
            }
            Entry::Occupied(mut entry) if !recovery && !entry.get().recovery => {
                entry.get_mut().count += 1;
            }
            Entry::Occupied(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "MQTT client ID conflicts with an in-process recovery session",
                ));
            }
        }
        Ok(Self(id.to_owned()))
    }
}

impl Drop for ClientIdLease {
    fn drop(&mut self) {
        if let Entry::Occupied(mut entry) = CLIENT_IDS.lock().entry(std::mem::take(&mut self.0)) {
            if entry.get().count == 1 {
                entry.remove();
            } else {
                entry.get_mut().count -= 1;
            }
        }
    }
}
