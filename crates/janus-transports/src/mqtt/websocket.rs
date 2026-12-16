//! Bounded RFC 6455 transport for the existing MQTT stream codec.
use bytes::{Buf, Bytes};
use futures_util::{Sink, Stream};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{
        Error, Message,
        client::IntoClientRequest,
        error::ProtocolError,
        http::{HeaderValue, Uri, header::SEC_WEBSOCKET_PROTOCOL, uri::Authority},
        protocol::WebSocketConfig,
    },
};

const PROTOCOL: HeaderValue = HeaderValue::from_static("mqtt");
const MAX_WIRE: usize = super::LIMIT + 5;

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid MQTT WebSocket endpoint",
    )
}

pub(super) fn uri(host: &str, port: u16, path: &str, tls: bool) -> io::Result<Uri> {
    // Avoid a second authority, fragment, host header injection, userinfo, or
    // a caller inadvertently passing a URL into the hostname/port interface.
    if port == 0
        || host.is_empty()
        || host
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')))
        || (host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err())
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.len() > 2048
        || path
            .bytes()
            .any(|b| !(0x21..=0x7e).contains(&b) || matches!(b, b'#' | b'\\'))
    {
        return Err(invalid());
    }
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    Uri::builder()
        .scheme(if tls { "wss" } else { "ws" })
        .authority(authority.parse::<Authority>().map_err(|_| invalid())?)
        .path_and_query(path)
        .build()
        .map_err(|_| invalid())
}
pub(super) async fn connect<T: AsyncRead + AsyncWrite + Unpin>(
    stream: T,
    uri: &Uri,
) -> io::Result<WebSocketIo<T>> {
    let mut request = uri.clone().into_client_request().map_err(into_io)?;
    request
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, PROTOCOL.clone());
    // Bound both individually and in aggregate across WS fragments.
    let config = WebSocketConfig::default()
        .read_buffer_size(16 * 1024)
        .write_buffer_size(0)
        .max_write_buffer_size(2 * MAX_WIRE)
        .max_frame_size(Some(MAX_WIRE))
        .max_message_size(Some(MAX_WIRE));
    let (socket, response) = client_async_with_config(request, stream, Some(config))
        .await
        .map_err(into_io)?;
    let protocols = response.headers().get_all(SEC_WEBSOCKET_PROTOCOL);
    if protocols.iter().count() != 1 || protocols.iter().next() != Some(&PROTOCOL) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "MQTT WebSocket subprotocol not negotiated",
        ));
    }
    Ok(WebSocketIo {
        socket,
        bytes: Bytes::new(),
        flush_control: false,
        eof: false,
    })
}

pub(super) struct WebSocketIo<T> {
    socket: WebSocketStream<T>,
    bytes: Bytes,
    flush_control: bool,
    eof: bool,
}

fn into_io(err: Error) -> io::Error {
    match err {
        Error::Io(e) => e,
        Error::ConnectionClosed
        | Error::AlreadyClosed
        | Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => {
            io::ErrorKind::UnexpectedEof.into()
        }
        // Avoid exposing HTTP locations, cookies or server headers in the UI.
        Error::Http(response) => io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "MQTT WebSocket upgrade refused: HTTP {}",
                response.status().as_u16()
            ),
        ),
        _ => io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid MQTT WebSocket frame or handshake",
        ),
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin> AsyncRead for WebSocketIo<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        output: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let me = self.get_mut();
        if output.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        loop {
            if me.flush_control {
                match std::task::ready!(Pin::new(&mut me.socket).poll_flush(cx)) {
                    Ok(()) | Err(Error::ConnectionClosed) if me.eof => return Poll::Ready(Ok(())),
                    Ok(()) => {
                        me.flush_control = false;
                        // Poll the next application data independently so
                        // a stream of WS control frames can't monopolize a poll.
                        cx.waker().wake_by_ref();
                        return Poll::Pending;
                    }
                    Err(e) => return Poll::Ready(Err(into_io(e))),
                }
            }
            if me.eof {
                return Poll::Ready(Ok(()));
            }
            if !me.bytes.is_empty() {
                let n = output.remaining().min(me.bytes.len());
                output.put_slice(&me.bytes[..n]);
                me.bytes.advance(n);
                return Poll::Ready(Ok(()));
            }
            match std::task::ready!(Pin::new(&mut me.socket).poll_next(cx)) {
                Some(Ok(Message::Binary(bytes))) => me.bytes = bytes,
                Some(Ok(Message::Ping(_))) => me.flush_control = true, // Tungstenite queues Pong.
                Some(Ok(Message::Pong(_))) => {}
                Some(Ok(Message::Close(_))) => {
                    me.eof = true;
                    me.flush_control = true;
                }
                None => return Poll::Ready(Ok(())),
                Some(Err(e)) => return Poll::Ready(Err(into_io(e))),
                _ => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "MQTT requires binary WebSocket messages",
                    )));
                }
            }
            // Yield if already-buffered control or empty messages keep coming.
            if me.bytes.is_empty() && !me.flush_control && !me.eof {
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
        }
    }
}
impl<T: AsyncRead + AsyncWrite + Unpin> AsyncWrite for WebSocketIo<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        if bytes.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut socket = Pin::new(&mut self.get_mut().socket);
        std::task::ready!(socket.as_mut().poll_ready(cx)).map_err(into_io)?;
        let n = bytes.len().min(MAX_WIRE);
        socket
            .start_send(Message::Binary(Bytes::copy_from_slice(&bytes[..n])))
            .map_err(into_io)?;
        Poll::Ready(Ok(n))
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().socket)
            .poll_flush(cx)
            .map_err(into_io)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().socket)
            .poll_close(cx)
            .map_err(into_io)
    }
}
