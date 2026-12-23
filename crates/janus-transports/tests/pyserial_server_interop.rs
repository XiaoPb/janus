//! Opt-in independent pySerial RFC2217 server interoperability.
//! Requires Python with pySerial 3.5; no real serial port is opened.
use janus_core::{ConnectParams, Direction, SerialFlowControl};
use janus_transports::rfc2217::Rfc2217Client;
use janus_transports::{SerialLineControl, Transport};
use std::{
    io::{BufRead, BufReader},
    net::{Ipv4Addr, SocketAddr},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(5);
const SERVER: &str = r#"
import socket, sys, time
import serial
from serial.rfc2217 import PortManager
assert serial.__version__ == "3.5", serial.__version__
mode = sys.argv[1]
fixture = bytes([0x00, 0xff, 0xff, 0x11, 0x13, 0x0d, 0x0a, 0x80])
class Wire:
    def __init__(self, sock):
        self.sock = sock
    def write(self, data):
        self.sock.sendall(data)

with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as listener:
    listener.bind(("127.0.0.1", 0))
    listener.listen(1)
    listener.settimeout(5)
    print(listener.getsockname()[1], flush=True)
    sock, _ = listener.accept()
    with sock, serial.serial_for_url("loop://", timeout=0, write_timeout=1) as port:
        sock.settimeout(0.05)
        sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        manager = PortManager(port, Wire(sock))
        expires = time.monotonic() + 12
        received = bytearray()
        while time.monotonic() < expires:
            try:
                network = sock.recv(4096)
                if not network:
                    break
                payload = b"".join(manager.filter(network))
                if payload:
                    received.extend(payload)
                    assert len(received) <= len(fixture)
                    assert port.write(payload) == len(payload)
            except socket.timeout:
                pass
            if port.in_waiting:
                echo = port.read(port.in_waiting)
                sock.sendall(b"".join(manager.escape(echo)))
            manager.check_modem_lines()
        else:
            raise AssertionError("connection did not close before deadline")
        assert received == fixture, bytes(received).hex()
        assert (port.baudrate, port.bytesize, port.parity, port.stopbits) == (57600, 8, 'N', 1)
        assert (port.xonxoff, port.rtscts) == (mode == "xonxoff", mode == "rtscts")
        assert not port.dtr
        if mode != "rtscts":
            assert not port.rts
        assert not port.break_condition
print("PASS", flush=True)
"#;

struct RunningServer {
    child: Child,
    lines: mpsc::Receiver<String>,
}
impl RunningServer {
    fn start(mode: &str) -> Self {
        let executable =
            std::env::var_os("JANUS_PYSERIAL_PYTHON").unwrap_or_else(|| "python".into());
        let mut child = Command::new(executable)
            .args(["-u", "-c", SERVER, mode])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start Python/pySerial 3.5");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                match line {
                    Ok(line) if tx.send(line.clone()).is_ok() => {}
                    _ => break,
                }
            }
        });
        Self { child, lines }
    }
    fn finish(&mut self) {
        assert_eq!(
            self.lines.recv_timeout(DEADLINE).expect("server result"),
            "PASS"
        );
        let deadline = Instant::now() + DEADLINE;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "pySerial server: {status}");
                return;
            }
            assert!(Instant::now() < deadline, "pySerial server did not exit");
            thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for RunningServer {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[test]
#[ignore = "requires independent Python/pySerial 3.5; uses a synthetic loop:// port"]
fn pyserial_server_interoperates_with_janus_rfc_client() {
    let fixture = [0x00, 0xff, 0xff, 0x11, 0x13, 0x0d, 0x0a, 0x80];
    for (name, flow_control) in [
        ("none", SerialFlowControl::None),
        ("xonxoff", SerialFlowControl::XonXoff),
        ("rtscts", SerialFlowControl::RtsCts),
    ] {
        let mut server = RunningServer::start(name);
        let port: u16 = server
            .lines
            .recv_timeout(DEADLINE)
            .expect("server port")
            .parse()
            .expect("ephemeral port");
        let mut client = Rfc2217Client::new(
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            ConnectParams {
                baud_rate: 57_600,
                flow_control,
                ..Default::default()
            },
        )
        .unwrap();
        client.open().unwrap();
        let packets = client.subscribe();
        client.send(&fixture).unwrap();
        let deadline = Instant::now() + DEADLINE;
        let mut echoed = Vec::new();
        while echoed.len() < fixture.len() {
            let packet = packets
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("loopback data");
            if packet.direction == Direction::Rx {
                echoed.extend_from_slice(&packet.payload);
            }
        }
        assert_eq!(echoed, fixture, "{name}");
        client
            .set_serial_line(SerialLineControl::Dtr(false))
            .unwrap();
        if flow_control != SerialFlowControl::RtsCts {
            client
                .set_serial_line(SerialLineControl::Rts(false))
                .unwrap();
        }
        client
            .set_serial_line(SerialLineControl::Break(true))
            .unwrap();
        client
            .set_serial_line(SerialLineControl::Break(false))
            .unwrap();
        // Beyond the client cache freshness: query/observe a post-mutation
        // modem state. loop:// derives DSR from DTR and CTS from RTS.
        thread::sleep(Duration::from_millis(600));
        let status = client.serial_line_status().unwrap();
        assert!(!status.dsr, "{name}");
        if flow_control != SerialFlowControl::RtsCts {
            assert!(!status.cts, "{name}");
        }
        assert!(status.dcd && !status.ri, "loop:// dummy status, {name}");
        client.close().unwrap();
        server.finish();
    }
}
