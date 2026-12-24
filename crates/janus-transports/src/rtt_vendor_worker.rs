//! Runtime worker request dispatcher, separate from process transport and foreign ABI.
//! The factory independently verifies the reviewed profile, driver and installed DLL.
//! It is called only after handshake and a validated single Open request.
use super::rtt_vendor_contract as wire;
use std::io::{self, Read, Write};
use wire::{Catalog, Config, Error, Frame, Opcode, OpenRequest, Session, Vendor};
pub const HELLO: [u8; 16] = *b"JANUS-RTT-V5-001";
fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid RTT worker request")
}
fn code(error: Error) -> i32 {
    match error {
        Error::Vendor(n) if n < 0 => n,
        Error::NotReady => -2,
        Error::InvalidConfig | Error::InvalidCount | Error::InvalidCatalog => -1001,
        Error::DownDisabled => -1002,
        Error::Unverified => -1003,
        Error::CandidateChanged => -3001,
        Error::LibraryLoad => -3002,
        Error::AbiSymbolMissing => -3003,
        Error::AbiSymbolOwner => -3004,
        Error::RuntimeVersionMismatch => -3005,
        Error::StageFailed(stage) => -2000 - i32::from(stage as u8),
        Error::CleanupFailed { .. } => -1005,
        _ => -1006,
    }
}
fn failure(code: i32) -> Vec<u8> {
    let mut v = vec![1];
    v.extend(code.to_le_bytes());
    v
}
fn open_failure(is_vendor: bool, code: i32, verified_version: Option<u32>) -> Vec<u8> {
    let mut v = vec![1, u8::from(is_vendor)];
    v.extend(code.to_le_bytes());
    v.extend(verified_version.unwrap_or(0).to_le_bytes());
    v
}
fn reply(out: &mut impl Write, request: &Frame, payload: Vec<u8>) -> io::Result<()> {
    Frame {
        seq: request.seq,
        reply: true,
        opcode: request.opcode,
        payload,
    }
    .put(&mut *out)?;
    out.flush()
}
fn catalog_payload(c: &Catalog) -> io::Result<Vec<u8>> {
    if c.up.len() > wire::MAX_CATALOG_CHANNELS || c.down.len() > wire::MAX_CATALOG_CHANNELS {
        return Err(bad());
    }
    let mut out = vec![0, c.up.len() as u8, c.down.len() as u8];
    for item in c.up.iter().chain(&c.down) {
        if item.name.len() > 128 {
            return Err(bad());
        }
        out.push(item.number);
        out.extend(item.capacity.to_le_bytes());
        out.push(item.name.len() as u8);
        out.extend(item.name.as_bytes());
    }
    Ok(out)
}

/// The verified factory is internal; production must construct only from an
/// immutable reviewed profile. No evidence bit or DLL pathname is accepted in IPC.
pub fn serve<V: Vendor>(
    mut input: impl Read,
    mut output: impl Write,
    factory: impl FnOnce(&OpenRequest) -> Result<V, Error>,
) -> io::Result<()> {
    let mut hello = [0; 16];
    input.read_exact(&mut hello)?;
    if hello != HELLO {
        return Err(bad());
    }
    output.write_all(&HELLO)?;
    output.flush()?;
    let first = Frame::get(&mut input)?;
    if first.reply || first.seq != 1 || first.opcode != Opcode::Open {
        return Err(bad());
    }
    let request = OpenRequest::decode(&first.payload)?;
    let mut vendor = match factory(&request) {
        Ok(vendor) => vendor,
        Err(error) => {
            reply(&mut output, &first, open_failure(false, code(error), None))?;
            return Ok(());
        }
    };
    let actual_version = vendor.runtime_version();
    if actual_version == 0
        || actual_version > i32::MAX as u32
        || request
            .expected_version
            .is_some_and(|expected| expected != actual_version)
    {
        reply(
            &mut output,
            &first,
            open_failure(false, code(Error::RuntimeVersionMismatch), None),
        )?;
        return Ok(());
    }
    let mut session = match wire::open_admitted(&mut vendor, &request.config) {
        Ok(session) => session,
        Err(error) => {
            reply(
                &mut output,
                &first,
                open_failure(false, code(error), Some(actual_version)),
            )?;
            return if matches!(error, Error::CleanupFailed { .. }) {
                Err(bad())
            } else {
                Ok(())
            };
        }
    };
    // Start does not prove a valid control block or selected channel list.
    let catalog = match session.catalog() {
        Ok(catalog) => catalog,
        Err(error) => {
            let cleanup_failed = session.close().is_err();
            let (is_vendor, failure_code) = if cleanup_failed {
                (false, -1005)
            } else if let Error::Vendor(raw) = error {
                if raw < 0 {
                    (true, raw)
                } else {
                    (false, code(error))
                }
            } else {
                (false, code(error))
            };
            reply(
                &mut output,
                &first,
                open_failure(is_vendor, failure_code, Some(actual_version)),
            )?;
            return if cleanup_failed { Err(bad()) } else { Ok(()) };
        }
    };
    reply(&mut output, &first, session.open_receipt(actual_version))?;
    let result = serve_open(
        &mut input,
        &mut output,
        &mut session,
        &request.config,
        &catalog,
    );
    // Any malformed input/EOF/failure invokes exactly-once stop+close. An
    // uncertain close requires a nonzero child exit; no successful synthetic ACK.
    let closed = session.close().map_err(|_| bad());
    result.and(closed)
}
fn serve_open<V: Vendor>(
    input: &mut impl Read,
    output: &mut impl Write,
    session: &mut Session<'_, V>,
    config: &Config,
    catalog: &Catalog,
) -> io::Result<()> {
    let mut last = 1u32;
    let mut catalog_sent = false;
    loop {
        let request = Frame::get(&mut *input)?;
        if request.reply
            || last.checked_add(1) != Some(request.seq)
            || request.opcode == Opcode::Open
        {
            return Err(bad());
        }
        last = request.seq;
        let data = match request.opcode {
            Opcode::Catalog => {
                catalog_sent = true;
                catalog_payload(catalog)?
            }
            Opcode::Read if catalog_sent && !config.inspect_only => {
                let channel = request.payload[0];
                let count = u32::from_le_bytes(request.payload[1..].try_into().unwrap()) as usize;
                let mut bytes = vec![0; count + 1];
                match session.read_channel(channel, &mut bytes[1..]) {
                    Ok(n) => {
                        bytes.truncate(n + 1);
                        bytes
                    }
                    Err(error) => {
                        reply(output, &request, failure(code(error)))?;
                        return Err(bad());
                    }
                }
            }
            Opcode::Write if catalog_sent && !config.inspect_only => {
                match session.write(&request.payload) {
                    Ok(n) => {
                        let mut result = vec![0];
                        result.extend((n as u32).to_le_bytes());
                        result
                    }
                    Err(error) => {
                        reply(output, &request, failure(code(error)))?;
                        return Err(bad());
                    }
                }
            }
            Opcode::Close => {
                let result = session.close();
                reply(
                    output,
                    &request,
                    if result.is_ok() {
                        vec![0]
                    } else {
                        failure(-1005)
                    },
                )?;
                return result.map_err(|_| bad());
            }
            _ => {
                reply(output, &request, failure(-1002))?;
                return Err(bad());
            }
        };
        reply(output, &request, data)?;
    }
}
