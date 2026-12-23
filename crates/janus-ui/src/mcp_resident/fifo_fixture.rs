//! Production GUI drain regression using isolated synthetic scoped ingress.
//! No listener, token publication, hardware, or real settings are involved.
use super::{Capability, LocalAuth, Pending, Scope};
use crate::{JanusApp, pages};
use gpui_kit::{
    AppContext as _, Context, Entity, IntoElement, Render, TestAppContext, Window, div,
};
use janus_services::{
    AppEvent, AppService, Boundary, Direction, Packet, Route, ServiceMode, SessionKey,
    TransportEvent,
};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

const A: SessionKey = SessionKey {
    session_id: 971_061,
    epoch: 7,
};
const B: SessionKey = SessionKey {
    session_id: 971_062,
    epoch: 9,
};
const STALE: SessionKey = SessionKey {
    session_id: A.session_id,
    epoch: 6,
};
const REQUEST: u64 = 42;

struct Probe {
    owner: Entity<JanusApp>,
}
impl Render for Probe {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn filler(tx: &mpsc::Sender<AppEvent>) {
    for i in 0..600 {
        tx.send(AppEvent::TextLine {
            device_id: 971_063,
            direction: Direction::Rx,
            line: format!("unrelated fixture {i}"),
        })
        .unwrap();
    }
}

fn data(
    tx: &mpsc::Sender<AppEvent>,
    session: SessionKey,
    sequence: u64,
    direction: Direction,
    bytes: &[u8],
    request_id: Option<u64>,
) {
    tx.send(AppEvent::Transport {
        session,
        sequence,
        event: TransportEvent::Data {
            packet: Packet {
                timestamp: Instant::now(),
                direction,
                route: Route::Default,
                boundary: Boundary::Stream,
                payload: bytes.to_vec().into(),
                retain: false,
                mqtt_qos: None,
            },
            request_id,
        },
    })
    .unwrap();
}

#[gpui_kit::test]
fn mcp_fifo_drain_preserves_scoped_rx_ack_and_other_owner_on_close(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, visual) = cx.add_window_view(|window, cx| Probe {
        owner: cx.new(|cx| {
            JanusApp::new(
                window,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                pages::settings::Preferences::fixture(),
            )
        }),
    });
    let owner = visual.update(|_, cx| probe.read(cx).owner.clone());
    let (tx, rx) = mpsc::channel();
    visual.update(|_, cx| {
        owner.update(cx, |app, _| {
            let mut auth = LocalAuth::default();
            let a = auth.issue(Instant::now()).unwrap().0;
            let b = auth.issue(Instant::now()).unwrap().0;
            let resident = &mut app.preferences.mcp_resident;
            resident.set_capability(Capability::Receive, true);
            resident.set_capability(Capability::Send, true);
            resident.admit_client(a);
            resident.admit_client(b);
            resident.editing = Some(a);
            resident.toggle_device(a, A, "fixture A".into(), Scope::Tcp);
            resident.editing = Some(b);
            resident.toggle_device(b, B, "fixture B".into(), Scope::Tcp);
            for client in &mut resident.clients {
                let id = client.id;
                client.devices[0].route.requests.push(Pending {
                    client: id,
                    id: REQUEST,
                    until: Instant::now() + Duration::from_secs(30),
                    state: "pending",
                    lines: None,
                    udp_payload: None,
                });
            }
            app.events = rx;
        })
    });

    filler(&tx);
    data(&tx, A, 1, Direction::Rx, &[0, 0xff], None);
    data(&tx, STALE, 2, Direction::Rx, b"ignored", None);
    data(&tx, B, 1, Direction::Rx, b"other", None);
    filler(&tx);
    data(&tx, A, 2, Direction::Rx, b"ordered", None);
    data(&tx, STALE, 3, Direction::Tx, b"ignored", Some(REQUEST));
    data(&tx, A, 3, Direction::Tx, b"actual", Some(REQUEST));

    // First bounded callback cannot reach the authorized packet behind >512
    // unrelated events. No manual drains after this: only continuation wakes.
    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.drain_events(cx.background_executor().now()).publish(cx);
            let r = &app.preferences.mcp_resident;
            assert!(r.clients[0].devices[0].route.recent.is_empty());
            assert_eq!(r.clients[0].devices[0].route.requests[0].state, "pending");
        })
    });
    let mut complete = false;
    for _ in 0..64 {
        visual.run_until_parked();
        complete = visual.update(|_, cx| {
            let r = &owner.read(cx).preferences.mcp_resident;
            r.clients[0].devices[0].route.requests[0].state == "completed"
        });
        if complete {
            break;
        }
        visual.executor().advance_clock(Duration::from_millis(1));
    }
    assert!(complete, "scoped ACK never reached the resident");
    visual.update(|_, cx| {
        let r = &owner.read(cx).preferences.mcp_resident;
        let a = &r.clients[0].devices[0].route;
        let b = &r.clients[1].devices[0].route;
        assert_eq!(a.binding, Some(A));
        assert_eq!(
            a.recent.iter().copied().collect::<Vec<_>>(),
            b"\x00\xffordered"
        );
        assert_eq!(a.requests[0].state, "completed");
        assert_eq!(b.binding, Some(B));
        assert_eq!(b.recent.iter().copied().collect::<Vec<_>>(), b"other");
        assert_eq!(b.requests[0].state, "pending");
    });

    // Close only A, with more unrelated FIFO traffic and an independent
    // packet after Closing. The same-ID request on B remains pending.
    filler(&tx);
    tx.send(AppEvent::Transport {
        session: A,
        sequence: 4,
        event: TransportEvent::Closing,
    })
    .unwrap();
    data(&tx, B, 2, Direction::Rx, b"-still-live", None);
    tx.send(AppEvent::Transport {
        session: A,
        sequence: 5,
        event: TransportEvent::Closed {
            reason: "fixture complete".into(),
        },
    })
    .unwrap();
    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.drain_events(cx.background_executor().now()).publish(cx);
            assert_eq!(app.preferences.mcp_resident.clients[0].devices.len(), 1);
        })
    });
    let mut closed = false;
    for _ in 0..24 {
        visual.run_until_parked();
        closed = visual.update(|_, cx| {
            let r = &owner.read(cx).preferences.mcp_resident;
            r.clients[0].devices.is_empty()
                && r.clients[1].devices[0].route.recent.len() == b"other-still-live".len()
        });
        if closed {
            break;
        }
        visual.executor().advance_clock(Duration::from_millis(1));
    }
    assert!(closed, "FIFO close or unrelated session data stranded");
    visual.update(|_, cx| {
        let r = &owner.read(cx).preferences.mcp_resident;
        assert!(r.clients[0].devices.is_empty());
        let b = &r.clients[1].devices[0].route;
        assert_eq!(b.binding, Some(B));
        assert_eq!(
            b.recent.iter().copied().collect::<Vec<_>>(),
            b"other-still-live"
        );
        assert_eq!(b.requests[0].state, "pending");
    });
}
