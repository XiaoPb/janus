//! Narrow Windows-local byte pipe for independently selected peer processes.
//!
//! Not an MCP listener, operator authentication, or an installed-image check.
//! Only construct peers using a trusted local bootstrap (e.g. an owned child).
//! Caller must still perform invitation and native confirmation, bind the
//! result to this exact channel, and enforce app grants separately.
//! Requires a Tokio runtime with I/O and time enabled.
use super::pairing::PeerContext;
use std::{
    ffi::c_void,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle},
    },
    path::PathBuf,
    ptr,
    sync::{Arc, Mutex, Weak},
    time::Instant,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{NamedPipeClient, NamedPipeServer, PipeMode, ServerOptions},
    time::timeout_at,
};
use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL, LocalFree, WAIT_TIMEOUT},
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                SDDL_REVISION_1,
            },
            GetTokenInformation, IsValidSid, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
            TOKEN_GROUPS, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER, TokenLogonSid,
            TokenSessionId, TokenUser,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_OVERLAPPED, FILE_READ_ATTRIBUTES, FILE_READ_DATA,
            FILE_SHARE_MODE, FILE_WRITE_DATA, OPEN_EXISTING, SECURITY_IDENTIFICATION,
            SECURITY_SQOS_PRESENT, SYNCHRONIZE,
        },
        System::{
            Pipes::{GetNamedPipeClientProcessId, GetNamedPipeServerProcessId, PeekNamedPipe},
            Threading::{
                GetCurrentProcess, GetProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
                WaitForSingleObject,
            },
        },
    },
    core::{PCWSTR, PWSTR},
};

mod handshake;
pub use handshake::{
    AdapterCandidate, AdapterPending, AuthenticatedPipe, HostCandidate, HostPending,
    connect_candidate,
};

const PIPE_BUFFER: usize = 1024;
// FILE_READ_ATTRIBUTES is needed to open the Windows pipe; omit FILE_APPEND_DATA,
// which would also grant FILE_CREATE_PIPE_INSTANCE.
const ACCESS: u32 = FILE_READ_DATA.0 | FILE_WRITE_DATA.0 | FILE_READ_ATTRIBUTES.0 | SYNCHRONIZE.0;
const MAX_TOKEN_BYTES: usize = 4096;

fn denied() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "unverified local MCP peer")
}

fn expired() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "local MCP pipe deadline expired")
}

fn check_deadline(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        Err(expired())
    } else {
        Ok(())
    }
}

fn sys(err: windows::core::Error) -> io::Error {
    let code = err.code().0 as u32;
    if code & 0xffff_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        denied()
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn address(locator: [u8; 16]) -> String {
    use std::fmt::Write as _;
    let mut pipe = r"\\.\pipe\janus-mcp-".to_owned();
    for byte in locator {
        write!(pipe, "{byte:02x}").expect("writing to a String cannot fail");
    }
    pipe
}

struct LocalAlloc(*mut c_void);

impl Drop for LocalAlloc {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: this allocation was returned by an API documented to use LocalFree.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

#[derive(PartialEq, Eq)]
struct Identity {
    user_sid: String,
    logon_sid: String,
    session: u32,
}

#[repr(C)]
struct TokenBuffer {
    storage: [usize; MAX_TOKEN_BYTES / size_of::<usize>()],
    len: usize,
}

impl TokenBuffer {
    fn get(token: HANDLE, class: TOKEN_INFORMATION_CLASS) -> io::Result<Self> {
        let mut needed = 0u32;
        // SAFETY: this size probe supplies a valid output pointer, no input buffer.
        let probe = unsafe { GetTokenInformation(token, class, None, 0, &mut needed) };
        if probe.err().map(sys).and_then(|err| err.raw_os_error())
            != Some(ERROR_INSUFFICIENT_BUFFER.0 as i32)
            || needed == 0
            || needed as usize > MAX_TOKEN_BYTES
        {
            return Err(denied());
        }
        let mut result = Self {
            storage: [0; MAX_TOKEN_BYTES / size_of::<usize>()],
            len: 0,
        };
        let size = needed;
        let raw = result.storage.as_mut_ptr().cast();
        // SAFETY: aligned writable storage has at least size bytes.
        unsafe { GetTokenInformation(token, class, Some(raw), size, &mut needed) }.map_err(sys)?;
        if needed == 0 || needed > size {
            return Err(denied());
        }
        // TOKEN_USER and TOKEN_GROUPS embed absolute pointers into the returned
        // buffer. Copy only the SID bytes now, while their original addresses
        // are valid, before moving the buffer.
        let records = result.storage.as_ptr().cast::<u8>();
        if class == TokenUser {
            if (needed as usize) < size_of::<TOKEN_USER>() {
                return Err(denied());
            }
            // SAFETY: TokenUser layout, alignment and its upper bound are verified.
            let sid = unsafe { (*records.cast::<TOKEN_USER>()).User.Sid };
            result = Self::copy_sid(records, needed as usize, sid)?;
        } else if class == TokenLogonSid {
            if (needed as usize) < size_of::<TOKEN_GROUPS>() {
                return Err(denied());
            }
            // SAFETY: TokenLogonSid uses TOKEN_GROUPS; inspect first group only after count.
            let groups = unsafe { &*records.cast::<TOKEN_GROUPS>() };
            if groups.GroupCount != 1 {
                return Err(denied());
            }
            result = Self::copy_sid(records, needed as usize, groups.Groups[0].Sid)?;
        } else if class != TokenSessionId || needed != size_of::<u32>() as u32 {
            return Err(denied());
        } else {
            result.len = needed as usize;
        }
        Ok(result)
    }

    fn copy_sid(base: *const u8, len: usize, sid: PSID) -> io::Result<Self> {
        let offset = (sid.0 as usize)
            .checked_sub(base as usize)
            .ok_or_else(denied)?;
        if offset.checked_add(8).is_none_or(|end| end > len) {
            return Err(denied());
        }
        // SAFETY: verified SID header is entirely within initialized token bytes.
        let count = unsafe { *base.add(offset + 1) };
        if count > 15 {
            return Err(denied());
        }
        let size = 8 + 4 * usize::from(count);
        if offset.checked_add(size).is_none_or(|end| end > len) {
            return Err(denied());
        }
        let mut result = Self {
            storage: [0; MAX_TOKEN_BYTES / size_of::<usize>()],
            len: size,
        };
        // SAFETY: the bounded source subrange and aligned destination are both live and disjoint.
        unsafe {
            ptr::copy_nonoverlapping(base.add(offset), result.storage.as_mut_ptr().cast(), size)
        };
        Ok(result)
    }

    fn sid_string(&mut self) -> io::Result<String> {
        if self.len < 8 {
            return Err(denied());
        }
        let sid = PSID(self.storage.as_mut_ptr().cast());
        // SAFETY: a bounded, aligned SID copy was checked above; OS validates structural details.
        if !unsafe { IsValidSid(sid) }.as_bool() {
            return Err(denied());
        }
        let mut out = PWSTR::null();
        // SAFETY: checked SID and valid output pointer. On success allocation is LocalFree-owned.
        unsafe { ConvertSidToStringSidW(sid, &mut out) }.map_err(sys)?;
        let _owned = LocalAlloc(out.0.cast());
        // SAFETY: Windows returned an initialized NUL-terminated string.
        unsafe { out.to_string() }.map_err(|_| denied())
    }
}

fn identity(process: HANDLE) -> io::Result<Identity> {
    let mut token = HANDLE::default();
    // SAFETY: borrowed valid process handle and initialized output location.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }.map_err(sys)?;
    // SAFETY: Token query returned a uniquely owned valid handle.
    let owned_token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let token = HANDLE(owned_token.as_raw_handle());
    let user_sid = TokenBuffer::get(token, TokenUser)?.sid_string()?;
    let logon_sid = TokenBuffer::get(token, TokenLogonSid)?.sid_string()?;
    let session = TokenBuffer::get(token, TokenSessionId)?;
    // SAFETY: successful TokenSessionId query writes the leading aligned u32.
    let session = unsafe { *session.storage.as_ptr().cast::<u32>() };
    Ok(Identity {
        user_sid,
        logon_sid,
        session,
    })
}

fn own_identity() -> io::Result<Identity> {
    // SAFETY: the non-owned current-process pseudohandle is valid for this call.
    identity(unsafe { GetCurrentProcess() })
}

/// Retained process identity from independently acquired PID, not MCP input.
pub struct ExpectedPeer {
    process: OwnedHandle,
    pid: u32,
    identity: Identity,
}

impl ExpectedPeer {
    pub fn open(pid: u32) -> io::Result<Self> {
        if pid == 0 || pid == std::process::id() {
            return Err(denied());
        }
        // SAFETY: simple Win32 call returning an owned process handle; no inheritance.
        let raw = unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            )
        }
        .map_err(sys)?;
        // SAFETY: valid unique process handle just opened.
        let process = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        let peer = Self {
            process,
            pid,
            identity: identity(raw)?,
        };
        peer.verify(pid)?;
        Ok(peer)
    }

    fn image_path(&self) -> io::Result<PathBuf> {
        let mut text = vec![0; 32_768];
        let mut length = text.len() as u32;
        // SAFETY: retained process handle and a live writable UTF-16 buffer.
        unsafe {
            QueryFullProcessImageNameW(
                HANDLE(self.process.as_raw_handle()),
                PROCESS_NAME_WIN32,
                PWSTR(text.as_mut_ptr()),
                &mut length,
            )
        }
        .map_err(sys)?;
        let path = PathBuf::from(std::ffi::OsString::from_wide(
            text.get(..length as usize).ok_or_else(denied)?,
        ));
        if !path.is_absolute() {
            return Err(denied());
        }
        Ok(path)
    }

    fn verify(&self, observed_pid: u32) -> io::Result<()> {
        let process = HANDLE(self.process.as_raw_handle());
        // SAFETY: owned process handle remains open; zero timeout probes process liveness.
        if observed_pid != self.pid
            || unsafe { GetProcessId(process) } != self.pid
            || unsafe { WaitForSingleObject(process, 0) } != WAIT_TIMEOUT
            || self.identity != own_identity()?
            || self.identity != identity(process)?
            || unsafe { WaitForSingleObject(process, 0) } != WAIT_TIMEOUT
        {
            return Err(denied());
        }
        Ok(())
    }
}

pub struct PrivateServer(NamedPipeServer, [u8; 16]);

impl PrivateServer {
    pub fn create(locator: [u8; 16]) -> io::Result<Self> {
        let local = own_identity()?;
        // Logon SID is rendered by Windows, not supplied by a peer. Restrict the
        // sole ACE to the exact connector access; do not grant Everyone/Users.
        let sddl = utf16(&format!("D:P(A;;0x{ACCESS:08x};;;{})", local.logon_sid));
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: live NUL-terminated SDDL and a valid descriptor output pointer.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )
        }
        .map_err(sys)?;
        let _owned = LocalAlloc(descriptor.0);
        let mut attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        // SAFETY: Tokio forwards the initialized SECURITY_ATTRIBUTES immediately;
        // its descriptor remains alive until that call returns.
        let server = unsafe {
            ServerOptions::new()
                .pipe_mode(PipeMode::Byte)
                .first_pipe_instance(true)
                .max_instances(1)
                .reject_remote_clients(true)
                .in_buffer_size(PIPE_BUFFER as u32)
                .out_buffer_size(PIPE_BUFFER as u32)
                .create_with_security_attributes_raw(
                    address(locator),
                    ptr::from_mut(&mut attributes).cast(),
                )
        }?;
        Ok(Self(server, locator))
    }

    async fn accept_io(self, deadline: Instant) -> io::Result<PipeIo> {
        check_deadline(deadline)?;
        timeout_at(deadline.into(), self.0.connect())
            .await
            .map_err(|_| expired())??;
        check_deadline(deadline)?;
        Ok(PipeIo::Server(self.0))
    }

    pub async fn accept(self, peer: ExpectedPeer, deadline: Instant) -> io::Result<PrivatePipe> {
        let mut pipe = PrivatePipe::new(self.accept_io(deadline).await?, peer);
        pipe.peer_context()?;
        check_deadline(deadline)?;
        Ok(pipe)
    }
}

pub async fn connect(
    locator: [u8; 16],
    peer: ExpectedPeer,
    deadline: Instant,
) -> io::Result<PrivatePipe> {
    check_deadline(deadline)?;
    let mut pipe = PrivatePipe::new(open_client(locator)?, peer);
    pipe.peer_context()?;
    check_deadline(deadline)?;
    Ok(pipe)
}

fn open_client(locator: [u8; 16]) -> io::Result<PipeIo> {
    let name = utf16(&address(locator));
    // SAFETY: name is local, fixed-format and NUL-terminated. No broad GENERIC_WRITE;
    // identification SQOS and no SECURITY_ATTRIBUTES prohibit impersonation as client and inheritance.
    let raw = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            ACCESS,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
            None,
        )
    }
    .map_err(sys)?;
    // SAFETY: CreateFileW returned a uniquely owned handle; create the Tokio client
    // exactly once from it. from_raw_handle consumes it even if registration fails.
    let owned = unsafe { OwnedHandle::from_raw_handle(raw.0) };
    let client = unsafe { NamedPipeClient::from_raw_handle(owned.into_raw_handle()) }?;
    Ok(PipeIo::Client(client))
}

enum PipeIo {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

impl PipeIo {
    fn remote_ids(&self) -> io::Result<(u32, u32, u32)> {
        let (handle, server) = self.endpoint();
        let observed = remote_pid(handle, server)?;
        let local = std::process::id();
        let (host, client) = if server {
            (local, observed)
        } else {
            (observed, local)
        };
        Ok((host, client, observed))
    }

    fn endpoint(&self) -> (HANDLE, bool) {
        match self {
            Self::Server(pipe) => (HANDLE(pipe.as_raw_handle()), true),
            Self::Client(pipe) => (HANDLE(pipe.as_raw_handle()), false),
        }
    }

    fn context(&self, peer: &ExpectedPeer) -> io::Result<PeerContext> {
        let (host, client, observed) = self.remote_ids()?;
        peer.verify(observed)?;
        PeerContext::new(host, client, peer.identity.session).map_err(|_| denied())
    }
}

fn remote_pid(handle: HANDLE, server: bool) -> io::Result<u32> {
    let mut observed = 0;
    // SAFETY: caller borrows a live pipe handle of the matching role.
    unsafe {
        if server {
            GetNamedPipeClientProcessId(handle, &mut observed)
        } else {
            GetNamedPipeServerProcessId(handle, &mut observed)
        }
    }
    .map_err(sys)?;
    Ok(observed)
}

struct Endpoint {
    // Raw handle bits held only while its unique GuardedIo owner keeps it valid.
    handle: usize,
    server: bool,
    peer: Arc<ExpectedPeer>,
}

type Lease = Mutex<Option<Endpoint>>;

struct GuardedIo {
    io: PipeIo,
    lease: Arc<Lease>,
}

impl Drop for GuardedIo {
    fn drop(&mut self) {
        // Keep the OS handle alive until an in-flight zero-buffer probe returns.
        // This lock is never held across asynchronous I/O.
        self.lease.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
}

/// Read-only advisory check for one authenticated endpoint. A clone does not
/// own the pipe or extend its lifetime. Check immediately before the local
/// effect; a concurrent OS disconnect can always occur after the check.
#[derive(Clone)]
pub struct PipeLiveness(Weak<Lease>);

impl PipeLiveness {
    pub fn check(&self) -> io::Result<()> {
        let lease = self.0.upgrade().ok_or_else(denied)?;
        let slot = lease.try_lock().map_err(|_| denied())?;
        let endpoint = slot.as_ref().ok_or_else(denied)?;
        let handle = HANDLE(endpoint.handle as *mut c_void);
        endpoint.peer.verify(remote_pid(handle, endpoint.server)?)?;
        // SAFETY: the lease prevents handle teardown until this returns. Both
        // constructors use overlapped handles. A zero-buffer peek observes
        // connection state only: it reads/copies/consumes no queued bytes.
        unsafe { PeekNamedPipe(handle, None, 0, None, None, None) }.map_err(sys)
    }
}

/// Any failed, expired or cancelled I/O drops the complete channel. Dropping
/// this object does not signal an application grant; caller must revoke it.
pub struct PrivatePipe {
    io: Option<GuardedIo>,
    peer: Arc<ExpectedPeer>,
}

impl PrivatePipe {
    fn new(io: PipeIo, peer: ExpectedPeer) -> Self {
        let peer = Arc::new(peer);
        let (handle, server) = io.endpoint();
        let lease = Arc::new(Mutex::new(Some(Endpoint {
            handle: handle.0 as usize,
            server,
            peer: peer.clone(),
        })));
        Self {
            io: Some(GuardedIo { io, lease }),
            peer,
        }
    }

    fn liveness_guard(&self) -> io::Result<PipeLiveness> {
        let io = self.io.as_ref().ok_or_else(denied)?;
        let guard = PipeLiveness(Arc::downgrade(&io.lease));
        guard.check()?;
        Ok(guard)
    }

    pub fn peer_context(&mut self) -> io::Result<PeerContext> {
        let io = self.io.take().ok_or_else(denied)?;
        let context = io.io.context(&self.peer)?;
        self.io = Some(io);
        Ok(context)
    }

    pub async fn read_exact(&mut self, bytes: &mut [u8], deadline: Instant) -> io::Result<()> {
        let mut io = self.io.take().ok_or_else(denied)?;
        check_transfer(&io.io, &self.peer, bytes.len(), deadline)?;
        // Do not expose a partially read body, even if caller cancels this future.
        let mut scratch = [0; PIPE_BUFFER];
        let staged = &mut scratch[..bytes.len()];
        timeout_at(deadline.into(), async {
            match &mut io.io {
                PipeIo::Server(pipe) => pipe.read_exact(staged).await,
                PipeIo::Client(pipe) => pipe.read_exact(staged).await,
            }
        })
        .await
        .map_err(|_| expired())??;
        check_transfer(&io.io, &self.peer, bytes.len(), deadline)?;
        bytes.copy_from_slice(staged);
        self.io = Some(io);
        Ok(())
    }

    pub async fn write_all(&mut self, bytes: &[u8], deadline: Instant) -> io::Result<()> {
        let mut io = self.io.take().ok_or_else(denied)?;
        check_transfer(&io.io, &self.peer, bytes.len(), deadline)?;
        timeout_at(deadline.into(), async {
            match &mut io.io {
                PipeIo::Server(pipe) => pipe.write_all(bytes).await,
                PipeIo::Client(pipe) => pipe.write_all(bytes).await,
            }
        })
        .await
        .map_err(|_| expired())??;
        check_transfer(&io.io, &self.peer, bytes.len(), deadline)?;
        self.io = Some(io);
        Ok(())
    }
}

fn check_transfer(
    io: &PipeIo,
    peer: &ExpectedPeer,
    len: usize,
    deadline: Instant,
) -> io::Result<()> {
    if !(1..=PIPE_BUFFER).contains(&len) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid local MCP transfer size",
        ));
    }
    check_deadline(deadline)?;
    io.context(peer)?;
    check_deadline(deadline)
}
