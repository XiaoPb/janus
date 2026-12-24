//! Local JSON-only MCP Streamable HTTP transport (2025-11-25).
//! No listener is started until the owner calls bind and serve explicitly.
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, HOST, ORIGIN},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    convert::Infallible,
    future::Future,
    io,
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{Semaphore, oneshot},
    task::JoinSet,
};

pub const VERSION: &str = crate::mcp_local_rpc::VERSION;
pub const MAX_BODY: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(5);

pub struct Call {
    pub body: serde_json::Value,
    pub session_id: Option<String>,
    /// A bodyless, authenticated HTTP DELETE, not a JSON-RPC tool call.
    pub delete_session: bool,
}

pub struct Reply {
    pub body: Option<serde_json::Value>,
    pub session_id: Option<String>,
}

pub struct Listener(TcpListener);

impl Listener {
    /// Binding takes a port only: no DNS, wildcard, LAN or externally supplied address.
    pub async fn bind(port: u16) -> io::Result<Self> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .map(Self)
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.local_addr()
    }

    /// Auth must return a principal bound to an authorization generation. The
    /// application dispatcher must revalidate it immediately before side effects.
    /// The bearer never enters the dispatcher and is not logged here.
    pub async fn serve<A, P, H, F>(
        self,
        auth: A,
        handler: H,
        mut stop: oneshot::Receiver<()>,
    ) -> io::Result<()>
    where
        A: Fn(&str) -> Option<P> + Send + Sync + 'static,
        P: Send + 'static,
        H: Fn(P, Call) -> F + Send + Sync + 'static,
        F: Future<Output = Result<Reply, StatusCode>> + Send + 'static,
    {
        let host = format!("127.0.0.1:{}", self.local_addr()?.port());
        let gate = Arc::new(Semaphore::new(MAX_CONNECTIONS));
        let auth = Arc::new(auth);
        let handler = Arc::new(handler);
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = &mut stop => break,
                _ = tasks.join_next(), if !tasks.is_empty() => {},
                result = self.0.accept() => {
                    let (socket, peer) = result?;
                    if !peer.ip().is_loopback() {
                        continue;
                    }
                    let Ok(permit) = gate.clone().try_acquire_owned() else { continue };
                    let (auth, handler, host) = (auth.clone(), handler.clone(), host.clone());
                    tasks.spawn(async move {
                        let _permit = permit;
                        let service = service_fn(move |request| {
                            let (auth, handler, host) = (auth.clone(), handler.clone(), host.clone());
                            async move {
                                Ok::<_, Infallible>(match tokio::time::timeout(TIMEOUT, dispatch(request, &host, &*auth, &*handler)).await {
                                    Ok(response) => response,
                                    Err(_) => empty(StatusCode::REQUEST_TIMEOUT),
                                })
                            }
                        });
                        let mut builder = http1::Builder::new();
                        builder.timer(TokioTimer::new())
                            .header_read_timeout(TIMEOUT)
                            .keep_alive(false)
                            .max_headers(32)
                            .max_buf_size(8192);
                        let _ = builder.serve_connection(TokioIo::new(socket), service).await;
                    });
                }
            }
        }
        tasks.shutdown().await;
        Ok(())
    }
}

fn empty(code: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::default());
    *response.status_mut() = code;
    response.headers_mut().insert(
        CACHE_CONTROL,
        hyper::header::HeaderValue::from_static("no-store"),
    );
    response
}

async fn dispatch<P, F>(
    request: Request<Incoming>,
    host: &str,
    auth: &impl Fn(&str) -> Option<P>,
    handler: &impl Fn(P, Call) -> F,
) -> Response<Full<Bytes>>
where
    F: Future<Output = Result<Reply, StatusCode>>,
{
    let headers = request.headers();
    let one = |name: hyper::header::HeaderName| {
        let mut fields = headers.get_all(name).iter();
        let value = fields.next()?.to_str().ok()?;
        if fields.next().is_some() {
            None
        } else {
            Some(value)
        }
    };
    // Non-browser clients send no Origin. Decline all browser origins; no CORS.
    if one(HOST) != Some(host) || headers.contains_key(ORIGIN) {
        return empty(StatusCode::FORBIDDEN);
    }
    if request.uri().path_and_query().map(|p| p.as_str()) != Some("/mcp")
        || request.uri().authority().is_some()
    {
        return empty(StatusCode::NOT_FOUND);
    }
    let delete_session = request.method() == Method::DELETE;
    if request.method() != Method::POST && !delete_session {
        let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
        response.headers_mut().insert(
            hyper::header::ALLOW,
            hyper::header::HeaderValue::from_static("POST, DELETE"),
        );
        return response;
    }
    let Some(principal) = one(AUTHORIZATION)
        .and_then(|value| value.split_once(' '))
        .filter(|(scheme, secret)| {
            scheme.eq_ignore_ascii_case("bearer") && !secret.is_empty() && secret.len() <= 256
        })
        .and_then(|(_, secret)| auth(secret))
    else {
        let mut response = empty(StatusCode::UNAUTHORIZED);
        response.headers_mut().insert(
            hyper::header::WWW_AUTHENTICATE,
            hyper::header::HeaderValue::from_static("Bearer"),
        );
        return response;
    };
    if !delete_session
        && !one(CONTENT_TYPE).is_some_and(|v| {
            v.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        })
    {
        return empty(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    if !delete_session
        && !one(ACCEPT).is_some_and(|v| {
            ["application/json", "text/event-stream"]
                .iter()
                .all(|media| {
                    v.split(',')
                        .any(|part| part.trim().eq_ignore_ascii_case(media))
                })
        })
    {
        return empty(StatusCode::NOT_ACCEPTABLE);
    }
    let protocol = hyper::header::HeaderName::from_static("mcp-protocol-version");
    let protocol = if headers.contains_key(&protocol) {
        let Some(version) =
            one(protocol).filter(|version| crate::mcp_local_rpc::valid_version_proposal(version))
        else {
            return empty(StatusCode::BAD_REQUEST);
        };
        Some(version.to_owned())
    } else {
        None
    };
    let session_name = hyper::header::HeaderName::from_static("mcp-session-id");
    let session_id = if headers.contains_key(&session_name) {
        let Some(id) = one(session_name).filter(|id| {
            !id.is_empty()
                && id.len() <= 128
                && id.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        }) else {
            return empty(StatusCode::BAD_REQUEST);
        };
        Some(id.to_owned())
    } else {
        None
    };
    // Once a session ID is present, only its actually negotiated legacy
    // revision is supported. Omission is inferred from the exact session ID
    // by LocalRpc; this does not authenticate or create a session.
    if (delete_session || session_id.is_some()) && protocol.as_deref().is_some_and(|v| v != VERSION)
    {
        return empty(StatusCode::BAD_REQUEST);
    }
    // DELETE carries only the validated session header. Reject any body and
    // route through the same authenticated application dispatcher as POST.
    if delete_session {
        if session_id.is_none() {
            return empty(StatusCode::BAD_REQUEST);
        }
        if Limited::new(request.into_body(), 0)
            .collect()
            .await
            .is_err()
        {
            return empty(StatusCode::BAD_REQUEST);
        }
        return match handler(
            principal,
            Call {
                body: serde_json::Value::Null,
                session_id,
                delete_session,
            },
        )
        .await
        {
            Ok(reply) if reply.body.is_none() && reply.session_id.is_none() => {
                empty(StatusCode::NO_CONTENT)
            }
            Ok(_) => empty(StatusCode::INTERNAL_SERVER_ERROR),
            Err(error) => empty(error),
        };
    }
    if one(hyper::header::CONTENT_LENGTH)
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|len| len > MAX_BODY as u64)
    {
        return empty(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let Ok(data) = Limited::new(request.into_body(), MAX_BODY).collect().await else {
        return empty(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&data.to_bytes()) else {
        return empty(StatusCode::BAD_REQUEST);
    };
    if !body.is_object() {
        return empty(StatusCode::BAD_REQUEST);
    }
    // Before initialize completes the header (if present) is a proposal,
    // not an already negotiated version. Accept only the matching proposal;
    // LocalRpc returns the actually implemented legacy revision.
    if body["method"] == "initialize" && session_id.is_none() {
        if let Some(version) = protocol.as_deref()
            && body["params"]["protocolVersion"].as_str() != Some(version)
        {
            return empty(StatusCode::BAD_REQUEST);
        }
    } else if protocol.as_deref().is_some_and(|v| v != VERSION) {
        return empty(StatusCode::BAD_REQUEST);
    }
    match handler(
        principal,
        Call {
            body,
            session_id,
            delete_session,
        },
    )
    .await
    {
        Err(error) => empty(error),
        Ok(reply) => {
            let mut response = if let Some(body) = reply.body {
                let Ok(bytes) = serde_json::to_vec(&body) else {
                    return empty(StatusCode::INTERNAL_SERVER_ERROR);
                };
                if bytes.len() > MAX_BODY {
                    return empty(StatusCode::INTERNAL_SERVER_ERROR);
                }
                let mut response = empty(StatusCode::OK);
                *response.body_mut() = Full::new(Bytes::from(bytes));
                response.headers_mut().insert(
                    CONTENT_TYPE,
                    hyper::header::HeaderValue::from_static("application/json"),
                );
                response
            } else {
                empty(StatusCode::ACCEPTED)
            };
            if let Some(id) = reply.session_id {
                let Ok(id) = hyper::header::HeaderValue::from_str(&id) else {
                    return empty(StatusCode::INTERNAL_SERVER_ERROR);
                };
                response.headers_mut().insert("mcp-session-id", id);
            }
            response
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn round_trip(addr: SocketAddr, raw: String) -> String {
        let mut peer = tokio::net::TcpStream::connect(addr).await.unwrap();
        peer.write_all(raw.as_bytes()).await.unwrap();
        let mut response = String::new();
        tokio::time::timeout(Duration::from_secs(2), peer.read_to_string(&mut response))
            .await
            .unwrap()
            .unwrap();
        response
    }

    #[tokio::test]
    async fn authenticates_before_dispatch_and_bounds_the_local_endpoint() {
        let listener = Listener::bind(0).await.unwrap();
        let addr = listener.local_addr().unwrap();
        assert_eq!(addr.ip(), Ipv4Addr::LOCALHOST);
        let count = Arc::new(AtomicUsize::new(0));
        let handler_count = count.clone();
        let (stop, done) = oneshot::channel();
        let task = tokio::spawn(listener.serve(
            |secret| (secret == "test-key").then_some(31_u32),
            move |identity, call| {
                handler_count.fetch_add(1, Ordering::SeqCst);
                async move {
                    assert_eq!(identity, 31);
                    assert_eq!(call.session_id.as_deref(), Some("client-session"));
                    let body = (call.body["method"] != "notifications/initialized")
                        .then(|| serde_json::json!({"id":call.body["id"]}));
                    Ok(Reply {
                        body,
                        session_id: None,
                    })
                }
            },
            done,
        ));
        let make = |method: &str, path: &str, host: &str, secret: &str, extra: &str, body: &str| {
            format!(
                "{method} {path} HTTP/1.1\r\nHost: {host}\r\nAuthorization: Bearer {secret}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nMcp-Session-Id: client-session\r\n{extra}Content-Length: {}\r\n\r\n{body}",
                body.len()
            )
        };
        let host = addr.to_string();
        let body = r#"{"id":1,"method":"tools/list","jsonrpc":"2.0"}"#;
        for (expected, request) in [
            (
                "403",
                make("POST", "/mcp", "example.invalid", "test-key", "", body),
            ),
            (
                "403",
                make(
                    "POST",
                    "/mcp",
                    &host,
                    "test-key",
                    "Origin: https://example.invalid\r\n",
                    body,
                ),
            ),
            (
                "404",
                make("POST", "/mcp?extra", &host, "test-key", "", body),
            ),
            ("405", make("GET", "/mcp", &host, "test-key", "", body)),
            ("400", make("DELETE", "/mcp", &host, "test-key", "", body)),
            ("401", make("DELETE", "/mcp", &host, "wrong", "", "")),
            (
                "400",
                make(
                    "DELETE",
                    "/mcp",
                    &host,
                    "test-key",
                    "Mcp-Session-Id: duplicate\r\n",
                    "",
                ),
            ),
            ("401", make("POST", "/mcp", &host, "wrong", "", body)),
            (
                "400",
                make(
                    "POST",
                    "/mcp",
                    &host,
                    "test-key",
                    "Mcp-Protocol-Version: 2026-07-28\r\n",
                    body,
                ),
            ),
            ("400", make("POST", "/mcp", &host, "test-key", "", "[")),
        ] {
            let response = round_trip(addr, request).await;
            assert!(
                response.starts_with(&format!("HTTP/1.1 {expected}")),
                "{response}"
            );
        }
        assert_eq!(count.load(Ordering::SeqCst), 0);
        // An oversized declared request is rejected without waiting for its body.
        let big = make(
            "POST",
            "/mcp",
            &host,
            "test-key",
            "",
            &"x".repeat(MAX_BODY + 1),
        );
        let oversized_headers = format!("{}\r\n\r\n", big.split_once("\r\n\r\n").unwrap().0);
        let response = round_trip(addr, oversized_headers).await;
        assert!(response.starts_with("HTTP/1.1 413"), "{response}");
        assert_eq!(count.load(Ordering::SeqCst), 0);
        let response = round_trip(addr, make("POST", "/mcp", &host, "test-key", "", body)).await;
        assert!(response.starts_with("HTTP/1.1 200"));
        assert!(response.ends_with(r#"{"id":1}"#), "{response}");
        let note = r#"{"method":"notifications/initialized","jsonrpc":"2.0"}"#;
        let response = round_trip(addr, make("POST", "/mcp", &host, "test-key", "", note)).await;
        assert!(response.starts_with("HTTP/1.1 202"));
        assert_eq!(count.load(Ordering::SeqCst), 2);
        stop.send(()).unwrap();
        task.await.unwrap().unwrap();
        assert!(tokio::net::TcpStream::connect(addr).await.is_err());
    }
}
