use janus_transports::mqtt::{self, Mqtt311Options};
use std::{path::Path, time::Duration};

const WAIT: Duration = Duration::from_secs(2);

#[test]
fn web_socket_connectors_reject_invalid_targets_before_io() {
    let opts = || Mqtt311Options::new("janus-ws-test").unwrap();
    for path in [
        "mqtt",
        "//mqtt",
        "/foo#fragment",
        "/white space",
        "/foo\r\nBar: evil",
    ] {
        assert!(
            mqtt::ws_session_with_options("127.0.0.1", 1, path, opts(), WAIT).is_err(),
            "{path:?}"
        );
        assert!(
            mqtt::wss_session_with_options(
                "127.0.0.1",
                1,
                path,
                Path::new("unused.pem"),
                opts(),
                WAIT
            )
            .is_err(),
            "{path:?}"
        );
    }
    for host in ["", "localhost/path", "someone@localhost", "ws://localhost"] {
        assert!(
            mqtt::ws_session_v5(host, 1, "/mqtt", opts(), WAIT).is_err(),
            "{host:?}"
        );
        assert!(
            mqtt::wss_session_v5(host, 1, "/mqtt", Path::new("unused.pem"), opts(), WAIT).is_err(),
            "{host:?}"
        );
    }
    assert!(mqtt::ws_session_with_options("127.0.0.1", 0, "/mqtt", opts(), WAIT).is_err());
}

#[test]
fn websocket_constructors_preserve_version_and_explicit_path_and_tls() {
    let opts = || Mqtt311Options::new("janus-ws-test").unwrap();
    assert!(
        mqtt::ws_session_with_options("127.0.0.1", 1, "/mqtt?test=value", opts(), WAIT).is_ok()
    );
    assert!(
        mqtt::ws_session_v5("::1", 1, "/mqtt", opts().with_clean_session(false), WAIT).is_err()
    );
    assert!(mqtt::ws_session_v5("::1", 1, "/mqtt", opts(), WAIT).is_ok());
    assert!(
        mqtt::wss_session_v5(
            "localhost",
            1,
            "/mqtt",
            Path::new("deferred.pem"),
            opts(),
            WAIT
        )
        .is_ok()
    );
}

use futures_util::{SinkExt, StreamExt};
use janus_transports::SessionTransport;
use janus_transports::session::{Control, Event, SendRequest};
use std::{net::TcpListener, thread};
use tokio_tungstenite::{
    accept_hdr_async,
    tungstenite::{
        Message,
        handshake::server::{Request, Response},
        http::{HeaderValue, StatusCode},
    },
};

fn broker(
    version: u8,
    mode: &'static str,
) -> (u16, std::sync::mpsc::Receiver<()>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let (pong_seen, pong) = std::sync::mpsc::channel();
    let peer = thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            tokio::time::timeout(WAIT + WAIT, async {
                let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                let (stream, _) = listener.accept().await.unwrap();
                let handshake = accept_hdr_async(stream, |request: &Request, mut response: Response| {
                    assert_eq!(request.uri().path_and_query().unwrap().as_str(), "/custom/mqtt?sample=1");
                    assert_eq!(request.headers()["Sec-WebSocket-Protocol"], "mqtt");
                    if mode == "redirect" {
                        let mut reject = tokio_tungstenite::tungstenite::handshake::server::ErrorResponse::new(None);
                        *reject.status_mut() = StatusCode::TEMPORARY_REDIRECT;
                        reject.headers_mut().insert("Location", HeaderValue::from_static("/redirected"));
                        return Err(reject);
                    }
                    if mode != "missing" {
                        response.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static("mqtt"));
                    }
                    Ok(response)
                }).await;
                if mode == "redirect" { assert!(handshake.is_err()); return; }
                let mut ws = handshake.unwrap();
                if mode == "missing" {
                    assert!(!matches!(ws.next().await, Some(Ok(Message::Binary(_)))));
                    return;
                }
                let Message::Binary(hello) = ws.next().await.unwrap().unwrap() else { panic!("CONNECT was not binary"); };
                assert_eq!(&hello[..10], &[0x10, (hello.len() - 2) as u8, 0, 4, b'M',b'Q',b'T',b'T',version,2]);
                let ack: &[u8] = if version == 4 { &[0x20,2,0,0] } else { &[0x20,3,0,0,0] };
                ws.send(Message::Binary(ack[..2].to_vec().into())).await.unwrap();
                ws.send(Message::Binary(ack[2..].to_vec().into())).await.unwrap();
                if mode == "text" {
                    ws.send(Message::Text("not MQTT".into())).await.unwrap();
                    return;
                }
                ws.send(Message::Ping(b"ping".to_vec().into())).await.unwrap();
                let Message::Pong(pong) = ws.next().await.unwrap().unwrap() else { panic!("missing WS Pong"); };
                assert_eq!(pong.as_ref(), b"ping");
                pong_seen.send(()).unwrap();
                let Message::Binary(sub) = ws.next().await.unwrap().unwrap() else { panic!("invalid SUBSCRIBE") };
                assert_eq!(sub[0],0x82);
                let id = [sub[2],sub[3]];
                let mut recv = if version==4 { vec![0x90,3,id[0],id[1],0] } else { vec![0x90,4,id[0],id[1],0,0] };
                recv.extend_from_slice(if version==4 { b"\x30\x04\0\x01xA" } else { b"\x30\x05\0\x01x\0A" });
                ws.send(Message::Binary(recv.into())).await.unwrap();
                let Message::Binary(tx) = ws.next().await.unwrap().unwrap() else { panic!("not binary PUBLISH") };
                assert_eq!(tx.as_ref(), if version==4 { b"\x30\x04\0\x01xB".as_slice() } else { b"\x30\x05\0\x01x\0B".as_slice() });
                let Message::Binary(disconnect) = ws.next().await.unwrap().unwrap() else { panic!("not binary DISCONNECT") };
                assert_eq!(disconnect.as_ref(), b"\xe0\0");
                assert!(matches!(ws.next().await, Some(Ok(Message::Close(_)))));
            }).await.unwrap();
        });
    });
    (port, pong, peer)
}

fn connect_ws(version: u8, port: u16) -> janus_transports::session::Session {
    let opts = Mqtt311Options::new("janus-ws-test").unwrap();
    let sub = "/custom/mqtt?sample=1";
    if version == 4 {
        mqtt::ws_session_with_options("127.0.0.1", port, sub, opts, WAIT)
    } else {
        mqtt::ws_session_v5("127.0.0.1", port, sub, opts, WAIT)
    }
    .unwrap()
    .0
}

#[test]
fn binary_loopback_preserves_versions_split_coalesced_mqtt_and_ws_ping() {
    for version in [4, 5] {
        let (port, pong, peer) = broker(version, "good");
        let mut session = connect_ws(version, port);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        // Allow the test peer's independent WebSocket ping to precede MQTT SUBSCRIBE.
        pong.recv_timeout(WAIT).unwrap();
        let request = session.execute(Control::Subscribe("x".into())).unwrap();
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::MqttSubscriptionGranted{request_id,..} if request_id==request)
        );
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::CommandCompleted{request_id,result:Ok(())} if request_id==request)
        );
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{packet,request_id:None} if packet.payload.as_ref()==b"A")
        );
        let request = session.send(SendRequest::topic("x", *b"B")).unwrap();
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{packet,request_id:Some(id)} if id==request && packet.payload.as_ref()==b"B")
        );
        session.close().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed {
                reason: "closed".into()
            }
        );
        peer.join().unwrap();
    }
}

#[test]
fn rejects_missing_mqtt_subprotocol_redirect_and_text() {
    for mode in ["missing", "redirect", "text"] {
        let (port, _pong, peer) = broker(4, mode);
        let mut session = connect_ws(4, port);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        if mode == "text" {
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        }
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Error(janus_transports::TransportError::Io(
                std::io::ErrorKind::InvalidData,
                _
            ))
        ));
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed { .. }
        ));
        peer.join().unwrap();
    }
}

#[test]
#[ignore = "requires Python websockets and cryptography; local synthetic certificates only"]
fn wss_loopback_verifies_ca_hostname_and_both_mqtt_versions() {
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    };
    struct Fixture(Child, std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            for path in ["ca.pem", "wrong-ca/ca.pem", "wrong-host/ca.pem"] {
                let _ = std::fs::remove_file(self.1.join(path));
            }
            let _ = std::fs::remove_dir(self.1.join("wrong-ca"));
            let _ = std::fs::remove_dir(self.1.join("wrong-host"));
            let _ = std::fs::remove_dir(&self.1);
        }
    }
    let path = std::env::temp_dir().join(format!("janus-mqtt-wss-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/tests/mqtt_tls_loopback.py");
    let code = r#"
import asyncio, runpy, sys
from pathlib import Path
from websockets.asyncio.server import serve
make_tls=runpy.run_path(sys.argv[1])["server_context"]
async def main():
    root=Path(sys.argv[2])
    good=make_tls(root)
    other=root/"wrong-ca"; other.mkdir()
    make_tls(other)
    wrong=root/"wrong-host"; wrong.mkdir()
    make_tls.__globals__["HOST"]="127.0.0.2"
    wrong_name=make_tls(wrong)
    done=asyncio.Event(); versions=[]; resumed=[]
    async def handle(ws):
        assert ws.subprotocol=="mqtt"
        connect=await asyncio.wait_for(ws.recv(), 3)
        version=connect[8]
        if ws.request.path=="/resume":
            assert version==5 and connect[13:18]==bytes.fromhex("110000001e")
            assert connect[9]==(0 if resumed else 2)
            await ws.send(bytes.fromhex("2003010000" if resumed else "2003000000"))
            data=await asyncio.wait_for(ws.recv(),3)
            if not resumed:
                assert data==bytes.fromhex("320700017800010042")
                resumed.append(data)
                ws.transport.abort()
                return
            assert data==bytes([resumed[0][0]|8])+resumed[0][1:]
            await ws.send(bytes.fromhex("40020001"))
            assert await asyncio.wait_for(ws.recv(),3)==bytes.fromhex("e000")
            await asyncio.wait_for(ws.wait_closed(),3)
            print("WSS 3.1.1 + 5 and resume verified",flush=True)
            done.set()
            return
        assert ws.request.path=="/custom/mqtt?sample=1"
        assert version in (4,5) and version not in versions
        assert connect[2:8]==bytes.fromhex("00044d515454")
        await ws.send(bytes.fromhex("20020000" if version==4 else "2003000000"))
        msg=await asyncio.wait_for(ws.recv(),3)
        assert msg==bytes.fromhex("300400017841" if version==4 else "30050001780041")
        await ws.send(bytes.fromhex("300400017842" if version==4 else "30050001780042"))
        assert await asyncio.wait_for(ws.recv(),3)==bytes.fromhex("e000")
        await asyncio.wait_for(ws.wait_closed(),3)
        assert ws.close_code in (1000,1005)
        versions.append(version)
        assert versions in ([4],[4,5])
    async def no_mqtt(ws):
        print("wrong hostname reached MQTT",flush=True)
        done.set()
    async with serve(handle,"127.0.0.1",0,ssl=good,subprotocols=["mqtt"]) as a:
        async with serve(no_mqtt,"127.0.0.1",0,ssl=wrong_name,subprotocols=["mqtt"]) as b:
            print(a.sockets[0].getsockname()[1],b.sockets[0].getsockname()[1],flush=True)
            await asyncio.wait_for(done.wait(),10)
asyncio.run(main())
"#;
    let child = Command::new("python")
        .args(["-B", "-c", code])
        .arg(source)
        .arg(&path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut fixture = Fixture(child, path);
    let mut stdout = BufReader::new(fixture.0.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let ports: Vec<u16> = line
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect();
    for (version, port, ca, accepted) in [
        (4, ports[0], "wrong-ca/ca.pem", false),
        (5, ports[1], "wrong-host/ca.pem", false),
        (4, ports[0], "ca.pem", true),
        (5, ports[0], "ca.pem", true),
    ] {
        let options = Mqtt311Options::new("janus-wss-test").unwrap();
        let ca = fixture.1.join(ca);
        let p = "/custom/mqtt?sample=1";
        let (mut session, _ready) = if version == 4 {
            mqtt::wss_session_with_options("127.0.0.1", port, p, &ca, options, WAIT)
        } else {
            mqtt::wss_session_v5("127.0.0.1", port, p, &ca, options, WAIT)
        }
        .unwrap();
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        if accepted {
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
            let id = session.send(SendRequest::topic("x", *b"A")).unwrap();
            assert!(
                matches!(events.recv_timeout(WAIT).unwrap(),Event::Data {request_id:Some(i),..} if i==id)
            );
            assert!(
                matches!(events.recv_timeout(WAIT).unwrap(),Event::Data {request_id:None,packet} if packet.payload.as_ref()==b"B")
            );
            session.close().unwrap();
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
            assert!(matches!(
                events.recv_timeout(WAIT).unwrap(),
                Event::Closed { .. }
            ));
        } else {
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
            assert!(matches!(
                events.recv_timeout(WAIT).unwrap(),
                Event::Error(_)
            ));
            assert!(matches!(
                events.recv_timeout(WAIT).unwrap(),
                Event::Closed { .. }
            ));
        }
    }
    let options = Mqtt311Options::new("wss-recover")
        .unwrap()
        .with_mqtt5_session(30, true)
        .unwrap();
    let (mut session, ready) = mqtt::wss_session_v5(
        "127.0.0.1",
        ports[0],
        "/resume",
        &fixture.1.join("ca.pem"),
        options,
        WAIT,
    )
    .unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    let id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("x", *b"B"),
            mqtt::MqttQos::AtLeastOnce,
        ))
        .unwrap();
    let event = events.recv_timeout(WAIT).unwrap();
    assert!(matches!(event, Event::Data{request_id:Some(r),..} if r == id));
    assert!(ready.snapshot().unwrap().session_present);
    assert_eq!(ready.mqtt5_session_expiry(), Some(30));
    session.close().unwrap();
    line.clear();
    stdout.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "WSS 3.1.1 + 5 and resume verified");
    assert!(fixture.0.wait().unwrap().success());
}

#[test]
fn abrupt_websocket_loss_recovers_both_mqtt_versions_without_replaying_extra_packets() {
    websocket_recovery(4);
    websocket_recovery(5);
}

fn websocket_recovery(version: u8) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    let peer = thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(WAIT + WAIT, async {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    let accept = || async {
                        let (socket, _) = listener.accept().await.unwrap();
                        accept_hdr_async(socket, |_: &Request, mut r: Response| {
                            r.headers_mut()
                                .insert("Sec-WebSocket-Protocol", HeaderValue::from_static("mqtt"));
                            Ok(r)
                        })
                        .await
                        .unwrap()
                    };
                    let mut first = accept().await;
                    let Message::Binary(hello) = first.next().await.unwrap().unwrap() else {
                        panic!("expected CONNECT");
                    };
                    assert_eq!(hello[8], version);
                    if version == 5 {
                        assert_eq!(hello[9], 2);
                        assert_eq!(&hello[13..18], &[0x11, 0, 0, 0, 30]);
                    }
                    first
                        .send(Message::Binary(
                            if version == 5 {
                                b"\x20\x03\0\0\0".as_slice()
                            } else {
                                b"\x20\x02\0\0".as_slice()
                            }
                            .to_vec()
                            .into(),
                        ))
                        .await
                        .unwrap();
                    let Message::Binary(original) = first.next().await.unwrap().unwrap() else {
                        panic!("expected binary publish")
                    };
                    let original_packet = if version == 5 {
                        b"\x32\x07\0\x01x\0\x01\0B".as_slice()
                    } else {
                        b"\x32\x06\0\x01x\0\x01B".as_slice()
                    };
                    assert_eq!(original.as_ref(), original_packet);
                    // No MQTT or WebSocket close frame, as after TCP transport loss.
                    drop(first);
                    let mut second = accept().await;
                    let mut next_hello = hello.to_vec();
                    if version == 5 {
                        next_hello[9] = 0;
                    }
                    assert_eq!(
                        second.next().await.unwrap().unwrap(),
                        Message::Binary(next_hello.into())
                    );
                    second
                        .send(Message::Binary(
                            if version == 5 {
                                b"\x20\x03\x01\0\0".as_slice()
                            } else {
                                b"\x20\x02\x01\0".as_slice()
                            }
                            .to_vec()
                            .into(),
                        ))
                        .await
                        .unwrap();
                    let Message::Binary(replay) = second.next().await.unwrap().unwrap() else {
                        panic!("expected binary replay")
                    };
                    let mut replay_packet = original_packet.to_vec();
                    replay_packet[0] |= 8;
                    assert_eq!(replay.as_ref(), replay_packet);
                    second
                        .send(Message::Binary(b"\x40\x02\0\x01".to_vec().into()))
                        .await
                        .unwrap();
                    assert_eq!(
                        second.next().await.unwrap().unwrap(),
                        Message::Binary(b"\xe0\0".to_vec().into())
                    );
                    assert!(matches!(second.next().await, Some(Ok(Message::Close(_)))));
                })
                .await
                .unwrap();
            });
    });
    let options = Mqtt311Options::new("ws-recover").unwrap();
    let (mut session, ready) = if version == 5 {
        mqtt::ws_session_v5(
            "127.0.0.1",
            port,
            "/mqtt",
            options.with_mqtt5_session(30, true).unwrap(),
            WAIT,
        )
    } else {
        mqtt::ws_session_with_options(
            "127.0.0.1",
            port,
            "/mqtt",
            options
                .with_clean_session(false)
                .with_in_process_recovery()
                .unwrap(),
            WAIT,
        )
    }
    .unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    let opened = events.recv_timeout(WAIT).unwrap();
    if opened != Event::Opened {
        let mut tail = vec![opened];
        let deadline = std::time::Instant::now() + WAIT;
        while !matches!(tail.last(), Some(Event::Closed { .. })) {
            match events.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            {
                Ok(event) => tail.push(event),
                Err(_) => break,
            }
        }
        let peer_failed = peer.join().is_err();
        panic!(
            "MQTT {version} WebSocket recovery initial handshake failed: {tail:?}; broker task failed={peer_failed}"
        );
    }
    let id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("x", *b"B"),
            mqtt::MqttQos::AtLeastOnce,
        ))
        .unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let evt = events
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap();
        if matches!(evt,Event::Data{request_id:Some(r),packet} if r==id && packet.payload.as_ref()==b"B")
        {
            break;
        }
    }
    assert_eq!(
        ready.snapshot(),
        Some(mqtt::MqttConnAck {
            session_present: true
        })
    );
    session.close().unwrap();
    // close() enqueues shutdown. Peer WS Close receipt/join alone does not
    // prove the old driver (and its process-wide recoverable ClientIdLease)
    // has retired. Preserve the same client ID in the next MQTT version and
    // wait for the real L0 terminal event, emitted only after driver return.
    let deadline = std::time::Instant::now() + WAIT;
    let mut tail = Vec::new();
    while !matches!(tail.last(), Some(Event::Closed { .. })) {
        let event = events
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap_or_else(|e| panic!("MQTT {version} close did not retire: {tail:?}: {e}"));
        tail.push(event);
    }
    let peer_finished = peer.join().is_ok();
    assert_eq!(
        tail,
        [
            Event::Closing,
            Event::Closed {
                reason: "closed".into()
            }
        ],
        "MQTT {version} close failure; broker task succeeded={peer_finished}"
    );
    assert!(peer_finished, "MQTT {version} broker task failed");
}
