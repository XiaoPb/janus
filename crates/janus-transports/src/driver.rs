//! Bridge native reads and completions into a single per-session FIFO.
use crate::{
    Transport, TransportError,
    session::{Command, Output, RequestId, Route, SendRequest},
};
use flume::{Receiver, Sender};

type Result = std::result::Result<(), TransportError>;

pub(crate) enum Notice {
    Rx(Vec<u8>),
    #[cfg(feature = "ble-native")]
    GattRx(crate::ble::Path, Vec<u8>),
    #[cfg(feature = "ble-native")]
    Written(RequestId, SendRequest, Result),
    #[cfg(feature = "ble-native")]
    ReadCompleted(RequestId, Result),
    End(Result),
}

pub(crate) fn notice_channel() -> (Sender<Notice>, Receiver<Notice>) {
    flume::bounded(128)
}

#[derive(Clone, Copy)]
pub(crate) enum WriteIntent {
    Default,
    #[cfg(feature = "ble-native")]
    Gatt(crate::ble::WriteMode),
}

enum Selected {
    Command(std::result::Result<Command, flume::RecvError>),
    Notice(std::result::Result<Notice, flume::RecvError>),
}

impl Notice {
    fn forward(self, out: &Output, route: &Route) -> Option<Result> {
        match self {
            Self::Rx(bytes) => out.rx(route.clone(), bytes, false),
            #[cfg(feature = "ble-native")]
            Self::GattRx(path, bytes) => out.rx(path.into(), bytes, false),
            #[cfg(feature = "ble-native")]
            Self::Written(id, request, result) => out.sent(id, request, result),
            #[cfg(feature = "ble-native")]
            Self::ReadCompleted(id, result) => out.completed(id, result),
            Self::End(result) => return Some(result),
        }
        None
    }
}

pub(crate) fn run<T: Transport + Send>(
    transport: &mut T,
    commands: Receiver<Command>,
    notices: Receiver<Notice>,
    out: Output,
    route: Route,
) -> Result {
    run_with(
        transport,
        commands,
        notices,
        out,
        route,
        |t, id, request, out, intent| {
            if !matches!(intent, WriteIntent::Default) {
                out.sent(id, request, Err(TransportError::Unsupported));
                return Ok(());
            }
            let result = t.send(&request.payload).map_err(|e| {
                use janus_core::diagnostic::{Domain, Operation};
                e.diagnosed(Domain::Other, Operation::Send)
            });
            out.sent(id, request, result.clone());
            result
        },
        #[cfg(feature = "ble-native")]
        |_, id, _, out| out.completed(id, Err(TransportError::Unsupported)),
    )
}

pub(crate) fn run_with<T: Transport + Send>(
    transport: &mut T,
    commands: Receiver<Command>,
    notices: Receiver<Notice>,
    out: Output,
    route: Route,
    write: impl Fn(&mut T, RequestId, SendRequest, &Output, WriteIntent) -> Result,
    #[cfg(feature = "ble-native")] read: impl Fn(&mut T, RequestId, crate::ble::Path, &Output),
) -> Result {
    let result = loop {
        match flume::Selector::new()
            .recv(&commands, Selected::Command)
            .recv(&notices, Selected::Notice)
            .wait()
        {
            Selected::Command(Ok(Command::Send(id, request))) => {
                if let Err(e) = write(transport, id, request, &out, WriteIntent::Default) {
                    break Err(e);
                }
            }
            #[cfg(feature = "ble-native")]
            Selected::Command(Ok(Command::GattWrite(id, request, mode))) => {
                if let Err(e) = write(transport, id, request, &out, WriteIntent::Gatt(mode)) {
                    break Err(e);
                }
            }
            #[cfg(feature = "ble-native")]
            Selected::Command(Ok(Command::BleMonitorRead(id, path))) => {
                read(transport, id, path, &out)
            }
            Selected::Command(Ok(Command::SetSerialLine(id, control))) => {
                out.serial_line_set(id, control, transport.set_serial_line(control));
            }
            Selected::Command(Ok(Command::ReadSerialLines(id))) => {
                out.serial_lines_read(id, transport.serial_line_status());
            }
            Selected::Command(Ok(Command::ConfigureSerial(id, params))) => {
                let result = transport.configure_serial(params);
                let fatal = matches!(&result, Err(TransportError::Operation(_)))
                    || matches!(&result, Err(TransportError::Diagnosed { incident, .. })
                        if incident.domain == janus_core::diagnostic::Domain::Rfc2217
                           && incident.operation == janus_core::diagnostic::Operation::Configure);
                let result = result.map_err(|e| {
                    use janus_core::diagnostic::{Domain, Operation};
                    if fatal {
                        e.diagnosed(Domain::Other, Operation::Configure)
                    } else {
                        e
                    }
                });
                out.completed(id, result.clone());
                if fatal {
                    break result;
                }
            }
            Selected::Command(Ok(Command::ConfigureSerialFraming(id, params))) => {
                let result = transport.configure_serial_framing(params);
                let fatal = matches!(&result, Err(TransportError::Operation(_)))
                    || matches!(&result, Err(TransportError::Diagnosed { incident, .. })
                        if incident.domain == janus_core::diagnostic::Domain::Rfc2217
                           && incident.operation == janus_core::diagnostic::Operation::Configure);
                let result = result.map_err(|e| {
                    use janus_core::diagnostic::{Domain, Operation};
                    if fatal {
                        e.diagnosed(Domain::Other, Operation::Configure)
                    } else {
                        e
                    }
                });
                out.completed(id, result.clone());
                if fatal {
                    break result;
                }
            }
            Selected::Command(Ok(
                Command::Subscribe(id, _, _)
                | Command::Mqtt5Subscribe(id, _, _)
                | Command::Unsubscribe(id, _),
            )) => {
                out.completed(id, Err(TransportError::Unsupported));
            }
            Selected::Command(Ok(Command::MqttPublish(id, request, _))) => {
                out.sent(id, request, Err(TransportError::Unsupported))
            }
            Selected::Notice(Ok(notice)) => {
                if let Some(end) = notice.forward(&out, &route) {
                    break end;
                }
            }
            _ => break Ok(()),
        }
    };

    // A reader can be waiting for space. Keep draining during join, including
    // any tail already queued when the close operation completes.
    std::thread::scope(|scope| {
        let (finished, done) = flume::bounded::<()>(0);
        let closing = scope.spawn(move || {
            let result = transport.close();
            drop(finished);
            result
        });
        let mut tail = Ok(());
        while let Some(notice) = flume::Selector::new()
            .recv(&done, |_| None)
            .recv(&notices, |notice| notice.ok())
            .wait()
        {
            if let Some(end) = notice.forward(&out, &route) {
                tail = tail.and(end);
            }
        }
        let close = closing
            .join()
            .map_err(|_| TransportError::Operation("transport close panicked".into()))?;
        for notice in notices.try_iter() {
            if let Some(end) = notice.forward(&out, &route) {
                tail = tail.and(end);
            }
        }
        result.and(tail).and(close)
    })
}
