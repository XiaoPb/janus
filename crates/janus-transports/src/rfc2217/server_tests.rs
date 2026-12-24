use super::*;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
struct Fake;
impl Read for Fake {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}
impl Write for Fake {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl SerialEndpoint for Fake {
    fn command(&mut self, request: Command) -> io::Result<Option<Command>> {
        Ok(Some(request))
    }
}
#[test]
fn loopback_server_echoes_actual_framing_ack() {
    let mut server =
        Rfc2217Server::start_with((Ipv4Addr::LOCALHOST, 0).into(), || Ok(Box::new(Fake))).unwrap();
    let mut client = TcpStream::connect(server.local_addr()).unwrap();
    client
        .set_read_timeout(Some(std::time::Duration::from_millis(500)))
        .unwrap();
    let mut negotiation = Negotiation::new(Role::Client);
    let mut parser = Decoder::default();
    client.write_all(&negotiation.start()).unwrap();
    let mut bytes = [0; 512];
    while !negotiation.ready() {
        let n = client.read(&mut bytes).unwrap();
        assert!(n > 0);
        parser.feed(&bytes[..n], |event| {
            if let Event::Option { verb, option } = event {
                client
                    .write_all(&negotiation.receive(verb, option))
                    .unwrap();
            }
        });
    }
    client
        .write_all(&Command::Baud(38400).encode(Role::Client).unwrap())
        .unwrap();
    let mut found = false;
    while !found {
        let n = client.read(&mut bytes).unwrap();
        assert!(n > 0);
        parser.feed(&bytes[..n], |event| {
            if let Event::Subnegotiation { data, .. } = event {
                found = Command::decode(Role::Client, &data) == Ok(Command::Baud(38400));
            }
        });
    }
    server.stop().unwrap();
}
#[test]
fn high_baud_loopback_client_requires_actual_exact_ack() {
    use crate::Transport;
    struct BaudPeer(bool);
    impl Read for BaudPeer {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            Fake.read(buffer)
        }
    }
    impl Write for BaudPeer {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            Fake.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            Fake.flush()
        }
    }
    impl SerialEndpoint for BaudPeer {
        fn command(&mut self, request: Command) -> io::Result<Option<Command>> {
            Ok(Some(match request {
                Command::Baud(rate) if self.0 && rate > 4_000_000 => Command::Baud(4_000_000),
                other => other,
            }))
        }
    }
    for clamp in [false, true] {
        let mut server = Rfc2217Server::start_with((Ipv4Addr::LOCALHOST, 0).into(), move || {
            Ok(Box::new(BaudPeer(clamp)))
        })
        .unwrap();
        let mut client = Rfc2217Client::new(
            server.local_addr(),
            janus_core::ConnectParams {
                baud_rate: 12_000_000,
                ..Default::default()
            },
        )
        .unwrap();
        let result = client.open();
        if clamp {
            let error = result.unwrap_err();
            assert!(error.to_string().contains("Refused"), "{error}");
        } else {
            result.unwrap();
        }
        client.close().unwrap();
        server.stop().unwrap();
    }
}

use std::collections::VecDeque;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

struct Echo {
    serial_to_net: VecDeque<u8>,
    commands: Arc<Mutex<Vec<Command>>>,
    closes: Arc<AtomicUsize>,
}
impl Drop for Echo {
    fn drop(&mut self) {
        self.closes.fetch_add(1, Ordering::SeqCst);
    }
}
impl Read for Echo {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.serial_to_net.is_empty() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let count = buf.len().min(self.serial_to_net.len());
        for byte in &mut buf[..count] {
            *byte = self.serial_to_net.pop_front().unwrap();
        }
        Ok(count)
    }
}
impl Write for Echo {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.serial_to_net.extend(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl SerialEndpoint for Echo {
    fn command(&mut self, request: Command) -> io::Result<Option<Command>> {
        self.commands.lock().unwrap().push(request.clone());
        Ok(Some(match request {
            // These simulate exact initial settings and no driver support for requested mark parity.
            Command::Baud(0) => Command::Baud(38400),
            Command::Parity(4) => Command::Parity(3),
            _ => request,
        }))
    }
}
type Fixture = (
    Rfc2217Server,
    Arc<AtomicUsize>,
    Arc<AtomicUsize>,
    Arc<Mutex<Vec<Command>>>,
);

fn echo_server() -> Fixture {
    let opens = Arc::new(AtomicUsize::new(0));
    let closes = Arc::new(AtomicUsize::new(0));
    let requests = Arc::new(Mutex::new(vec![]));
    let (open, close, commands) = (opens.clone(), closes.clone(), requests.clone());
    let server = Rfc2217Server::start_with((Ipv4Addr::LOCALHOST, 0).into(), move || {
        open.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(Echo {
            serial_to_net: VecDeque::new(),
            commands: commands.clone(),
            closes: close.clone(),
        }))
    })
    .unwrap();
    (server, opens, closes, requests)
}
fn bounded_socket(addr: std::net::SocketAddr) -> TcpStream {
    let socket = TcpStream::connect(addr).unwrap();
    socket
        .set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .unwrap();
    socket
}
fn negotiate(socket: &mut TcpStream) -> Decoder {
    let mut n = Negotiation::new(Role::Client);
    let mut d = Decoder::default();
    socket.write_all(&n.start()).unwrap();
    let mut packet = [0; 128];
    while !n.ready() {
        let count = socket.read(&mut packet).unwrap();
        assert!(count > 0);
        d.feed(&packet[..count], |e| {
            if let Event::Option { verb, option } = e {
                socket.write_all(&n.receive(verb, option)).unwrap();
            }
        });
    }
    d
}
fn assert_peer_closed(socket: &mut TcpStream) {
    let observed = socket.read(&mut [0; 1]);
    assert!(
        matches!(observed, Ok(0))
            || matches!(observed, Err(ref e) if e.kind() == io::ErrorKind::ConnectionReset),
        "expected EOF or connection reset, got {observed:?}"
    );
}

fn wait_for_server_status(server: &Rfc2217Server, expected: ServerStatus) {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        let observed = server.status();
        if observed == expected {
            return;
        }
        assert!(
            std::time::Instant::now() < until,
            "expected {expected:?}, got {observed:?}, last error: {:?}",
            server.last_error()
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn exclusive_lease_requires_negotiation_and_releases_on_disconnect() {
    let (mut server, opens, closes, commands) = echo_server();
    let addr = server.local_addr();
    let mut rogue = bounded_socket(addr);
    let mut start = [0; 15];
    rogue.read_exact(&mut start).unwrap();
    assert_eq!(server.status(), ServerStatus::Negotiating);
    assert_eq!(opens.load(Ordering::SeqCst), 0);
    // A competing socket is rejected even before the server opens serial.
    assert_peer_closed(&mut bounded_socket(addr));
    assert_eq!(opens.load(Ordering::SeqCst), 0);
    rogue.write_all(b"not telnet").unwrap();
    assert_peer_closed(&mut rogue);
    wait_for_server_status(&server, ServerStatus::Listening);
    assert_eq!(opens.load(Ordering::SeqCst), 0);

    let mut main = bounded_socket(addr);
    let mut d = negotiate(&mut main);
    // Client negotiation completion does not synchronize the server's lease.
    wait_for_server_status(&server, ServerStatus::Connected);
    assert_eq!(server.peer_addr(), Some(main.local_addr().unwrap()));
    assert_peer_closed(&mut bounded_socket(addr));
    assert_eq!(server.peer_addr(), Some(main.local_addr().unwrap()));
    assert_eq!(opens.load(Ordering::SeqCst), 1);
    let mut bytes = Command::Parity(4).encode(Role::Client).unwrap();
    bytes.extend(encode_data(&[255, 0, 128, 255]));
    main.write_all(&bytes).unwrap();
    let mut buf = [0; 128];
    let mut data = vec![];
    let mut reply = None;
    while data.len() < 4 || reply.is_none() {
        let count = main.read(&mut buf).unwrap();
        assert!(count > 0);
        d.feed(&buf[..count], |e| match e {
            Event::Data(b) => data.push(b),
            Event::Subnegotiation { data: b, .. } => {
                reply = Some(Command::decode(Role::Client, &b).unwrap())
            }
            _ => {}
        });
    }
    assert_eq!(data, [255, 0, 128, 255]);
    assert_eq!(reply, Some(Command::Parity(3)));
    assert_eq!(*commands.lock().unwrap(), [Command::Parity(4)]);
    drop(main);
    wait_for_server_status(&server, ServerStatus::Listening);
    assert_eq!(closes.load(Ordering::SeqCst), 1);
    assert_eq!(server.peer_addr(), None);
    let mut next = bounded_socket(addr);
    negotiate(&mut next);
    wait_for_server_status(&server, ServerStatus::Connected);
    assert_eq!(server.peer_addr(), Some(next.local_addr().unwrap()));
    server.stop().unwrap();
    assert_eq!(opens.load(Ordering::SeqCst), 2);
    assert_eq!(closes.load(Ordering::SeqCst), 2);
    assert_eq!(server.status(), ServerStatus::Stopped);
}

#[test]
#[ignore = "requires pySerial 3.5 installed in the current Python environment; fake serial only"]
fn pyserial_35_client_negotiates_and_echoes() {
    let (mut server, opens, closes, commands) = echo_server();
    let output=std::process::Command::new("python").args(["-c",r#"
import serial,sys
assert serial.__version__ == '3.5', serial.__version__
with serial.serial_for_url('rfc2217://127.0.0.1:' + sys.argv[1], 38400, bytesize=7, parity='E', stopbits=2, timeout=2) as port:
    payload = bytes([255, 0, 1, 255, 253, 128])
    assert port.write(payload) == len(payload)
    actual = port.read(len(payload))
    assert actual == payload, actual.hex()
"#,&server.local_addr().port().to_string()]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.stop().unwrap();
    assert_eq!(
        (opens.load(Ordering::SeqCst), closes.load(Ordering::SeqCst)),
        (1, 1)
    );
    let cmds = commands.lock().unwrap();
    for item in [
        Command::Baud(38400),
        Command::DataSize(7),
        Command::Parity(3),
        Command::StopSize(2),
        Command::Control(1),
        Command::Control(8),
        Command::Control(11),
        Command::Purge(1),
        Command::Purge(2),
    ] {
        assert!(cmds.contains(&item), "{item:?} not seen in {cmds:?}");
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires pySerial 3.5 and exclusive JANUS_TEST_PAIR=COM9:COM10"]
fn pyserial_rfc2217_virtual_uart_lines_and_bytes() {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let mut server = Rfc2217Server::start(
        (Ipv4Addr::LOCALHOST, 0).into(),
        crate::SerialConfig {
            port_name: "COM9".into(),
            baud_rate: 115_200,
            ..Default::default()
        },
    )
    .unwrap();
    let script = r#"
import serial, sys, time
assert serial.__version__ == "3.5"
with serial.Serial("COM10", 115200, timeout=1) as peer:
    with serial.serial_for_url("rfc2217://" + sys.argv[1], baudrate=115200, timeout=2) as remote:
        for rts, dtr in [(False, False), (True, False), (False, True), (False, False)]:
            remote.rts = rts
            remote.dtr = dtr
            until = time.monotonic() + 1
            while (peer.cts, peer.dsr, peer.cd) != (rts, dtr, dtr):
                assert time.monotonic() < until, (rts, dtr, peer.cts, peer.dsr, peer.cd)
                time.sleep(.01)
        # Verify the other direction: real virtual-pair input levels read
        # by Janus and forwarded as RFC modem notifications to pySerial.
        for rts, dtr in [(False, False), (True, True), (False, False)]:
            peer.rts = rts
            peer.dtr = dtr
            until = time.monotonic() + 2
            while (remote.cts, remote.dsr, remote.cd) != (rts, dtr, dtr):
                assert time.monotonic() < until, (rts, dtr, remote.cts, remote.dsr, remote.cd)
                time.sleep(.01)
        remote.break_condition = True
        remote.break_condition = False
        # Some virtual UART drivers inject a BREAK placeholder into RX.
        peer.reset_input_buffer()
        remote.reset_input_buffer()
        tx, rx = b"JANUS\xffTX\n", b"JANUS\xffRX\n"
        remote.write(tx)
        assert peer.read(len(tx)) == tx
        peer.write(rx)
        assert remote.read(len(rx)) == rx
        # Leave BREAK asserted at disconnect. pySerial close does not clear it;
        # the Janus server must release the old endpoint and clear safely.
        remote.break_condition = True
    peer.reset_input_buffer()
    with serial.serial_for_url("rfc2217://" + sys.argv[1], baudrate=115200, timeout=2) as next_remote:
        peer.reset_input_buffer()
        next_remote.write(b"REOPEN\xff")
        assert peer.read(7) == b"REOPEN\xff"
"#;
    let output = std::process::Command::new("python")
        .args(["-B", "-c", script, &server.local_addr().to_string()])
        .output()
        .expect("launch local pySerial fixture");
    server.stop().unwrap();
    assert!(
        output.status.success(),
        "RFC 2217 virtual pair fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    // Both the fixture process and network server must have dropped their endpoints.
    for name in ["COM9", "COM10"] {
        serialport::new(name, 115_200).open().unwrap();
    }
}

#[test]
fn modem_monitor_reports_initial_masked_edges_and_explicit_poll() {
    use super::server::ModemMonitor;
    let mut monitor = ModemMonitor::default();
    assert_eq!(monitor.observe(Some(0)), Some(0));
    assert_eq!(monitor.observe(Some(0x50)), Some(0x51)); // RI rising is not trailing edge
    assert_eq!(monitor.observe(Some(0x10)), Some(0x14)); // RI falling
    assert_eq!(monitor.observe(Some(0x10)), None);
    assert_eq!(monitor.set_mask(0x10), 0x10);
    assert_eq!(monitor.observe(Some(0)), Some(0)); // selected high-to-low
    assert_eq!(monitor.set_mask(0), 0);
    assert_eq!(monitor.observe(Some(0xf0)), None);
    assert_eq!(monitor.observe(None), None); // unavailable is not zero
    assert_eq!(monitor.set_mask(0xff), 0); // no currently observed capability
    assert_eq!(monitor.observe(Some(0xf0)), None); // acknowledged mask remains zero
    assert_eq!(monitor.set_mask(0xff), 0xff);
    assert_eq!(monitor.observe(Some(0)), Some(0x0f)); // all changed, RI fell
}

struct ModemFixture {
    input: Arc<Mutex<Option<u8>>>,
    break_active: Arc<AtomicUsize>,
    cleans: Arc<AtomicUsize>,
}
impl Read for ModemFixture {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}
impl Write for ModemFixture {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl SerialEndpoint for ModemFixture {
    fn command(&mut self, request: Command) -> io::Result<Option<Command>> {
        match request {
            Command::Control(5) => {
                self.break_active.store(1, Ordering::SeqCst);
                Ok(Some(Command::Control(5)))
            }
            _ => Ok(None),
        }
    }
    fn modem_state(&mut self) -> io::Result<Option<u8>> {
        Ok(*self.input.lock().unwrap())
    }
    fn cleanup(&mut self) -> io::Result<()> {
        self.break_active.store(0, Ordering::SeqCst);
        self.cleans.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

#[test]
fn real_tcp_modem_initial_mask_poll_and_break_cleanup() {
    let input = Arc::new(Mutex::new(Some(0)));
    let active = Arc::new(AtomicUsize::new(0));
    let cleans = Arc::new(AtomicUsize::new(0));
    let (pins, brk, clean) = (input.clone(), active.clone(), cleans.clone());
    let mut server = Rfc2217Server::start_with((Ipv4Addr::LOCALHOST, 0).into(), move || {
        Ok(Box::new(ModemFixture {
            input: pins.clone(),
            break_active: brk.clone(),
            cleans: clean.clone(),
        }))
    })
    .unwrap();
    let mut peer = bounded_socket(server.local_addr());
    // Decode a byte at a time to preserve an initial MODEMSTATE that follows
    // the final negotiation option in the same TCP segment.
    let mut n = Negotiation::new(Role::Client);
    let mut parser = Decoder::default();
    peer.write_all(&n.start()).unwrap();
    while !n.ready() {
        let mut byte = [0];
        peer.read_exact(&mut byte).unwrap();
        parser.feed(&byte, |event| {
            if let Event::Option { verb, option } = event {
                peer.write_all(&n.receive(verb, option)).unwrap();
            }
        });
    }
    let next = |peer: &mut TcpStream, parser: &mut Decoder| {
        loop {
            let mut byte = [0];
            let mut command = None;
            peer.read_exact(&mut byte).unwrap();
            parser.feed(&byte, |event| {
                if let Event::Subnegotiation { data, .. } = event {
                    command = Some(Command::decode(Role::Client, &data).unwrap());
                }
            });
            if let Some(command) = command {
                break command;
            }
        }
    };
    let send = |peer: &mut TcpStream, command: Command| {
        // Deliberately fragment every RFC subnegotiation at byte boundaries.
        for byte in command.encode(Role::Client).unwrap() {
            peer.write_all(&[byte]).unwrap();
        }
    };
    assert_eq!(next(&mut peer, &mut parser), Command::ModemState(0));
    *input.lock().unwrap() = Some(0x10);
    assert_eq!(next(&mut peer, &mut parser), Command::ModemState(0x11));
    send(&mut peer, Command::ModemMask(0x10));
    assert_eq!(next(&mut peer, &mut parser), Command::ModemMask(0x10));
    *input.lock().unwrap() = Some(0);
    assert_eq!(next(&mut peer, &mut parser), Command::ModemState(0));
    send(&mut peer, Command::ModemMask(0));
    assert_eq!(next(&mut peer, &mut parser), Command::ModemMask(0));
    *input.lock().unwrap() = Some(0xf0);
    send(&mut peer, Command::ModemState(0));
    assert_eq!(next(&mut peer, &mut parser), Command::ModemState(0xf0));
    send(&mut peer, Command::LineMask(0xff));
    assert_eq!(next(&mut peer, &mut parser), Command::LineMask(0));
    send(&mut peer, Command::Control(5));
    assert_eq!(next(&mut peer, &mut parser), Command::Control(5));
    assert_eq!(active.load(Ordering::SeqCst), 1);
    drop(peer);
    wait_for_server_status(&server, ServerStatus::Listening);
    assert_eq!(active.load(Ordering::SeqCst), 0);
    assert_eq!(cleans.load(Ordering::SeqCst), 1);
    server.stop().unwrap();
}
