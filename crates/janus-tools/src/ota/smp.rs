//! MCUmgr 0.20 transport. Keep a partial notification and surplus responses
//! across reads; MCUmgr validates opcode, sequence, response and image state.
use super::{LiveProgress, OtaChannel, OtaLink, UpgradeOptions};
use mcumgr_toolkit::{
    MCUmgrClient,
    client::{FirmwareUpdateParams, FirmwareUpdateStep},
    transport::{ReceiveError, SMP_HEADER_SIZE, SMP_TRANSFER_BUFFER_SIZE, SendError, Transport},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc::{Receiver, error::TryRecvError};

const TIMEOUT: Duration = Duration::from_secs(10);
struct Adapter {
    link: Arc<dyn OtaLink>,
    rx: Receiver<Vec<u8>>,
    pending: Vec<u8>,
    timeout: Duration,
    cancel: Arc<AtomicBool>,
}
impl Transport for Adapter {
    fn send_raw_frame(
        &mut self,
        header: [u8; SMP_HEADER_SIZE],
        data: &[u8],
    ) -> Result<(), SendError> {
        let mut frame = header.to_vec();
        frame.extend_from_slice(data);
        let payload = usize::from(self.link.mtu().max(23) - 3);
        for (index, part) in frame.chunks(payload).enumerate() {
            if self.cancel.load(Ordering::Acquire) {
                return Err(SendError::TransportError("cancelled".into()));
            }
            self.link
                .write(OtaChannel::Smp, part, Some(false))
                .map_err(|e| SendError::TransportError(e.into()))?;
            if index % 8 == 7 {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        Ok(())
    }
    fn recv_raw_frame<'a>(
        &mut self,
        buf: &'a mut [u8; SMP_TRANSFER_BUFFER_SIZE],
    ) -> Result<&'a [u8], ReceiveError> {
        let start = Instant::now();
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err(ReceiveError::TransportError("cancelled".into()));
            }
            if self.pending.len() >= SMP_HEADER_SIZE {
                let total = SMP_HEADER_SIZE
                    + usize::from(u16::from_be_bytes([self.pending[2], self.pending[3]]));
                if total > buf.len() {
                    self.pending.clear();
                    return Err(ReceiveError::FrameTooBig);
                }
                if self.pending.len() >= total {
                    buf[..total].copy_from_slice(&self.pending[..total]);
                    self.pending.drain(..total);
                    return Ok(&buf[..total]);
                }
            }
            if start.elapsed() >= self.timeout {
                return Err(ReceiveError::Timeout);
            }
            match self.rx.try_recv() {
                Ok(chunk) => self.pending.extend(chunk),
                Err(TryRecvError::Disconnected) => {
                    return Err(ReceiveError::TransportError("SMP disconnected".into()));
                }
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    }
    fn set_timeout(
        &mut self,
        timeout: Duration,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        self.timeout = timeout;
        Ok(())
    }
    fn max_smp_frame_size(&self) -> usize {
        // MCUmgr uses this together with peer buf_size. Keep ordinary
        // packets in a single ATT write when possible; for small ATT MTUs,
        // the first CBOR upload (length, offset, SHA) requires reassembly.
        usize::from(self.link.mtu().max(23) - 3).max(128)
    }
}
fn client(link: Arc<dyn OtaLink>, cancel: Arc<AtomicBool>) -> Result<MCUmgrClient, String> {
    if !link.supports(OtaChannel::Smp) {
        return Err("SMP service unavailable".into());
    }
    let rx = link.subscribe(OtaChannel::Smp)?;
    let client = MCUmgrClient::new_from_transport(Adapter {
        link,
        rx,
        pending: vec![],
        timeout: TIMEOUT,
        cancel,
    });
    client.set_timeout(TIMEOUT).map_err(|e| e.to_string())?;
    client.use_auto_frame_size().map_err(|e| e.to_string())?;
    Ok(client)
}
pub(super) fn preflight(link: Arc<dyn OtaLink>, cancel: Arc<AtomicBool>) -> Result<String, String> {
    let mtu = link.mtu();
    let client = client(link, cancel)?;
    if client.os_echo("ping").map_err(|e| e.to_string())? != "ping" {
        return Err("SMP echo mismatch".into());
    }
    let app = client
        .os_application_info(None)
        .map_err(|e| e.to_string())?;
    Ok(format!("{app} · MTU {mtu}"))
}
pub(super) fn upgrade(
    link: Arc<dyn OtaLink>,
    bytes: &[u8],
    options: UpgradeOptions,
    cancel: Arc<AtomicBool>,
    progress: LiveProgress,
) -> Result<(), String> {
    let client = client(link.clone(), cancel.clone())?;
    let mut uploaded = false;
    let mut notify = move |step: FirmwareUpdateStep, count: Option<(u64, u64)>| {
        if cancel.load(Ordering::Acquire) {
            return false;
        }
        let stage = match step {
            FirmwareUpdateStep::UploadingFirmware => {
                uploaded = true;
                "transferring"
            }
            FirmwareUpdateStep::QueryingDeviceState if uploaded => "verifying",
            FirmwareUpdateStep::ActivatingFirmware => "activating",
            FirmwareUpdateStep::TriggeringReboot => {
                link.mark_expected_disconnect();
                "rebooting"
            }
            _ => "preparing",
        };
        progress(stage.into(), count);
        true
    };
    client
        .firmware_update(
            bytes,
            None,
            FirmwareUpdateParams {
                bootloader_type: None,
                skip_reboot: false,
                force_confirm: options.force_confirm,
                upgrade_only: options.upgrade_only,
            },
            Some(&mut notify),
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ota::{self, Protocol};
    use ciborium::{Value, cbor};
    use sha2::{Digest, Sha256};
    use std::sync::Mutex;
    use tokio::sync::mpsc::{Sender, channel};

    #[derive(Default)]
    struct Peer {
        tx: Mutex<Option<Sender<Vec<u8>>>>,
        mtu: u16,
        pending: Mutex<Vec<u8>>,
        received: Mutex<Vec<u8>>,
        confirm: Mutex<Option<bool>>,
        upgrade_only: Mutex<Option<bool>>,
        reset: AtomicBool,
    }
    impl OtaLink for Peer {
        fn address(&self) -> String {
            "fixture".into()
        }
        fn mtu(&self) -> u16 {
            self.mtu
        }
        fn reconnect(&self, _: Option<String>) -> Result<(), String> {
            unreachable!()
        }
        fn indicates(&self, _: OtaChannel) -> bool {
            false
        }
        fn supports(&self, c: OtaChannel) -> bool {
            c == OtaChannel::Smp
        }
        fn subscribe(&self, c: OtaChannel) -> Result<Receiver<Vec<u8>>, String> {
            assert_eq!(c, OtaChannel::Smp);
            let (tx, rx) = channel(512);
            *self.tx.lock().unwrap() = Some(tx);
            Ok(rx)
        }
        fn write(&self, c: OtaChannel, frame: &[u8], response: Option<bool>) -> Result<(), String> {
            assert_eq!(c, OtaChannel::Smp);
            assert_eq!(response, Some(false));
            assert!(frame.len() <= usize::from(self.mtu - 3));
            let mut pending = self.pending.lock().unwrap();
            pending.extend_from_slice(frame);
            if pending.len() < 8
                || pending.len() < 8 + usize::from(u16::from_be_bytes([pending[2], pending[3]]))
            {
                return Ok(());
            }
            let frame = std::mem::take(&mut *pending);
            assert_eq!(
                frame.len(),
                8 + usize::from(u16::from_be_bytes([frame[2], frame[3]]))
            );
            let body: Value = ciborium::from_reader(&frame[8..]).unwrap();
            let field = |name: &str| {
                body.as_map()
                    .unwrap()
                    .iter()
                    .find(|(k, _)| k.as_text() == Some(name))
                    .map(|(_, v)| v)
            };
            let reply = match (frame[0] & 7, frame[5], frame[7]) {
                (0, 0, 6) => cbor!({"buf_size"=>244,"buf_count"=>2}),
                (0, 0, 0) => cbor!({"r"=>"ping"}),
                (0, 0, 7) => cbor!({"output"=>"v1"}),
                (0, 0, 8) if field("query").is_some() => cbor!({"mode"=>5,"no-downgrade"=>false}),
                (0, 0, 8) => cbor!({"bootloader"=>"MCUboot"}),
                (2, 1, 1) => {
                    let mut bytes = self.received.lock().unwrap();
                    let offset = field("off").unwrap().as_integer().unwrap();
                    assert_eq!(usize::try_from(offset).unwrap(), bytes.len());
                    if bytes.is_empty() {
                        *self.upgrade_only.lock().unwrap() =
                            field("upgrade").and_then(Value::as_bool);
                    }
                    bytes.extend(field("data").unwrap().as_bytes().unwrap());
                    cbor!({"off"=>bytes.len(),"match"=>true})
                }
                (op, 1, 0) => {
                    if op == 2 {
                        *self.confirm.lock().unwrap() = field("confirm").and_then(Value::as_bool);
                        let bytes = self.received.lock().unwrap();
                        let hash = field("hash").unwrap().as_bytes().unwrap();
                        assert_eq!(hash.as_slice(), &bytes[bytes.len() - 32..]);
                    }
                    cbor!({"images"=>[{
                        "slot"=>0,"version"=>"1.0.0","hash"=>Value::Bytes(vec![1;32]),
                        "active"=>true,"confirmed"=>true,"bootable"=>true
                    }]})
                }
                (2, 0, 5) => {
                    self.reset.store(true, Ordering::Release);
                    cbor!({})
                }
                other => panic!("unexpected: {other:?}"),
            }
            .unwrap();
            let mut out = frame[..8].to_vec();
            out[0] += 1;
            ciborium::into_writer(&reply, &mut out).unwrap();
            let size = (out.len() - 8) as u16;
            out[2..4].copy_from_slice(&size.to_be_bytes());
            for part in out.chunks(5) {
                self.tx
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .try_send(part.to_vec())
                    .unwrap();
            }
            Ok(())
        }
    }
    #[test]
    fn live_smp_preflight_upload_test_or_confirm_and_reset() {
        let mut image = vec![0; 1024];
        image[..4].copy_from_slice(&[61, 184, 243, 150]);
        image[8] = 32;
        image[12..16].copy_from_slice(&992u32.to_le_bytes());
        image[20] = 2;
        let digest = Sha256::digest(&image);
        image.extend([7, 105, 40, 0, 16, 0, 32, 0]);
        image.extend(digest);
        let pkg = ota::build(Protocol::Smp, "app.bin".into(), image.clone(), None, None).unwrap();
        for (mtu, force_confirm) in [(23, false), (23, true), (247, false), (247, true)] {
            let peer = Arc::new(Peer {
                mtu,
                ..Default::default()
            });
            let cancel = Arc::new(AtomicBool::new(false));
            assert!(
                ota::preflight(peer.clone(), Protocol::Smp, cancel.clone())
                    .unwrap()
                    .contains("v1")
            );
            ota::upgrade(
                peer.clone(),
                &pkg,
                UpgradeOptions {
                    force_confirm,
                    upgrade_only: true,
                    ..Default::default()
                },
                cancel,
                Arc::new(|_, _| {}),
            )
            .unwrap();
            assert_eq!(*peer.received.lock().unwrap(), image);
            assert_eq!(*peer.upgrade_only.lock().unwrap(), Some(true));
            assert_eq!(*peer.confirm.lock().unwrap(), Some(force_confirm));
            assert!(peer.reset.load(Ordering::Acquire));
        }
    }
}
