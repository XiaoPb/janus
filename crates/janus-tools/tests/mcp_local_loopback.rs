//! Actual loopback HTTP with a synthetic tool and simulated local trust UI.
use hyper::StatusCode;
use janus_tools::{
    mcp_local_auth::{ClientToken, Decision, LocalAuth},
    mcp_local_http::{Listener, Reply, VERSION},
    mcp_local_rpc::LocalRpc,
};
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
    sync::oneshot,
};

struct HttpResponse {
    status: u16,
    session_id: Option<String>,
    body: Value,
}

async fn post(
    address: SocketAddr,
    bearer: &ClientToken,
    session: Option<&str>,
    payload: Value,
) -> HttpResponse {
    post_with_version(address, bearer, session, payload, Some(VERSION)).await
}

async fn post_with_version(
    address: SocketAddr,
    bearer: &ClientToken,
    session: Option<&str>,
    payload: Value,
    version: Option<&str>,
) -> HttpResponse {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut conn = BufReader::new(TcpStream::connect(address).await.unwrap());
        let body = payload.to_string();
        let session_header = session
            .map(|id| format!("Mcp-Session-Id: {id}\r\n"))
            .unwrap_or_default();
        let version_header=version.map(|v|format!("Mcp-Protocol-Version: {v}\r\n")).unwrap_or_default();
        let headers = format!(
            "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n{version_header}Accept: application/json, text/event-stream\r\nContent-Type: application/json\r\nExpect: 100-continue\r\n{session_header}Content-Length: {}\r\n\r\n",
            bearer.expose(),
            body.len()
        );
        conn.get_mut().write_all(headers.as_bytes()).await.unwrap();

        // Authentication may reject the request before reading the body. Wait
        // for 100 Continue, otherwise the server can close with unread bytes.
        let (mut status, mut head) = read_head(&mut conn).await;
        if status == 100 {
            conn.get_mut().write_all(body.as_bytes()).await.unwrap();
            (status, head) = read_head(&mut conn).await;
        }
        assert!(status >= 200, "expected a final HTTP response");
        let header = |name: &str| {
            head.iter().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case(name).then(|| value.trim())
            })
        };
        assert!(header("transfer-encoding").is_none(), "fixture expects fixed-length HTTP bodies");
        let length = header("content-length")
            .expect("fixture response should have Content-Length")
            .parse::<usize>()
            .unwrap();
        assert!(length <= 64 * 1024, "unexpected fixture response size");
        let mut raw = vec![0; length];
        conn.read_exact(&mut raw).await.unwrap();
        HttpResponse {
            status,
            session_id: header("mcp-session-id").map(str::to_owned),
            body: if raw.is_empty() { Value::Null } else { serde_json::from_slice(&raw).unwrap() },
        }
    })
    .await
    .expect("loopback response before deadline")
}

async fn delete_session(
    address: SocketAddr,
    bearer: &ClientToken,
    session: Option<&str>,
    extra: &str,
) -> u16 {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut conn = BufReader::new(TcpStream::connect(address).await.unwrap());
        let session_header = session
            .map(|id| format!("Mcp-Session-Id: {id}\r\n"))
            .unwrap_or_default();
        let headers = format!(
            "DELETE /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nMcp-Protocol-Version: {VERSION}\r\n{session_header}{extra}Content-Length: 0\r\n\r\n",
            bearer.expose()
        );
        conn.get_mut().write_all(headers.as_bytes()).await.unwrap();
        read_head(&mut conn).await.0
    })
    .await
    .expect("loopback DELETE response before deadline")
}
async fn read_head(conn: &mut BufReader<TcpStream>) -> (u16, Vec<String>) {
    let mut status_line = String::new();
    assert_ne!(conn.read_line(&mut status_line).await.unwrap(), 0);
    let status = status_line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let mut fields = Vec::new();
    loop {
        let mut line = String::new();
        assert_ne!(
            conn.read_line(&mut line).await.unwrap(),
            0,
            "incomplete HTTP response"
        );
        if line == "\r\n" {
            return (status, fields);
        }
        assert!(fields.len() < 32, "unexpected fixture response headers");
        fields.push(line);
    }
}

#[tokio::test]
async fn fixture_finishes_on_framed_401_without_waiting_for_tcp_close() {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let address = listener.local_addr().unwrap();
    let (_, bearer) = LocalAuth::default().issue(Instant::now()).unwrap();
    let (finished, keep_open) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut headers = Vec::new();
        while !headers.ends_with(b"\r\n\r\n") {
            assert!(headers.len() < 8192);
            headers.push(socket.read_u8().await.unwrap());
        }
        socket
            .write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        // A complete HTTP response need not coincide with TCP EOF.
        let _ = keep_open.await;
    });
    let response = post(address, &bearer, None, json!({"method": "initialize"})).await;
    assert_eq!(response.status, 401);
    assert_eq!(response.body, Value::Null);
    finished.send(()).unwrap();
    server.await.unwrap();
}

#[tokio::test]
async fn first_use_approval_session_ownership_and_revocation_through_http() {
    let listener = Listener::bind(0).await.unwrap();
    let address = listener.local_addr().unwrap();
    assert_eq!(address.ip(), Ipv4Addr::LOCALHOST);
    let auth = Arc::new(Mutex::new(LocalAuth::default()));
    let (client, bearer) = auth.lock().unwrap().issue(Instant::now()).unwrap();
    let (other, other_bearer) = auth.lock().unwrap().issue(Instant::now()).unwrap();
    let rpc = Arc::new(Mutex::new(LocalRpc::default()));
    let pending = Arc::new(Mutex::new(Vec::new()));
    let calls = Arc::new(AtomicUsize::new(0));
    let auth_gate = auth.clone();
    let auth_dispatch = auth.clone();
    let prompt_queue = pending.clone();
    let rpc_dispatch = rpc.clone();
    let tool_calls = calls.clone();
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(listener.serve(
        move |secret| {
            match auth_gate
                .lock()
                .unwrap()
                .authorize(&format!("Bearer {secret}"), Instant::now())
            {
                Decision::Trusted(client) => Some(client),
                Decision::FirstUse(client) => {
                    prompt_queue.lock().unwrap().push(client);
                    None
                }
                _ => None,
            }
        },
        move |client, call| {
            let mut rpc = rpc_dispatch.lock().unwrap();
            let result = if auth_dispatch.lock().unwrap().is_trusted(client) {
                if call.delete_session {
                    let status =
                        rpc.delete(client, call.session_id.as_deref().unwrap(), Instant::now());
                    return std::future::ready(match status {
                        204 => Ok(Reply {
                            body: None,
                            session_id: None,
                        }),
                        other => Err(StatusCode::from_u16(other).unwrap()),
                    });
                }
                let reply = rpc.handle(
                    client,
                    call.session_id.as_deref(),
                    call.body,
                    Instant::now(),
                    &json!([{"name":"fixture_read","inputSchema":{"type":"object"}}]),
                    |name, _| {
                        assert_eq!(name, "fixture_read");
                        tool_calls.fetch_add(1, Ordering::SeqCst);
                        json!({"content":[{"type":"text","text":"fixture"}]})
                    },
                );
                match reply.status {
                    200 | 202 => Ok(Reply {
                        body: reply.body,
                        session_id: reply.session_id,
                    }),
                    other => Err(StatusCode::from_u16(other).unwrap()),
                }
            } else {
                Err(StatusCode::UNAUTHORIZED)
            };
            std::future::ready(result)
        },
        stopped,
    ));

    let init = || {
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"loopback-fixture","version":"1"}
        }})
    };
    let initialized = || json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    let call =
        || json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"fixture_read"}});
    assert_eq!(post(address, &bearer, None, init()).await.status, 401);
    assert_eq!(post(address, &bearer, None, init()).await.status, 401);
    assert_eq!(*pending.lock().unwrap(), [client]);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(auth.lock().unwrap().approve(client, Instant::now()));
    let proposal = |version: &str| {
        let mut body = init();
        body["params"]["protocolVersion"] = json!(version);
        body
    };
    for invalid in ["latest", "2025-02-29", "2025-13-01"] {
        let malformed =
            post_with_version(address, &bearer, None, proposal(invalid), Some(invalid)).await;
        assert_eq!(malformed.status, 400);
        let invalid_body = post_with_version(address, &bearer, None, proposal(invalid), None).await;
        assert_eq!(invalid_body.status, 200);
        assert_eq!(invalid_body.body["error"]["code"], -32602);
        assert!(invalid_body.session_id.is_none());
    }
    let mismatch = post_with_version(
        address,
        &bearer,
        None,
        proposal("2025-06-18"),
        Some(VERSION),
    )
    .await;
    assert_eq!(mismatch.status, 400);
    let duplicate = post_with_version(
        address,
        &bearer,
        None,
        init(),
        Some("2025-11-25\r\nMcp-Protocol-Version: 2025-11-25"),
    )
    .await;
    assert_eq!(duplicate.status, 400);
    let probe = json!({"jsonrpc":"2.0","id":42,"method":"server/discover","params":{}});
    assert_eq!(
        post_with_version(address, &bearer, None, probe, Some("2026-07-28"))
            .await
            .status,
        400,
        "legacy HTTP must not advertise modern support"
    );
    let no_header = post_with_version(address, &bearer, None, proposal("2025-03-26"), None).await;
    assert_eq!(no_header.status, 200);
    assert_eq!(no_header.body["result"]["protocolVersion"], VERSION);
    assert_eq!(
        delete_session(address, &bearer, no_header.session_id.as_deref(), "").await,
        204
    );
    let session = {
        let reply = post_with_version(
            address,
            &bearer,
            None,
            proposal("2025-06-18"),
            Some("2025-06-18"),
        )
        .await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["result"]["protocolVersion"], VERSION);
        reply.session_id.unwrap()
    };
    assert_eq!(
        post_with_version(
            address,
            &bearer,
            Some(&session),
            initialized(),
            Some("2025-06-18")
        )
        .await
        .status,
        400
    );
    assert_eq!(
        post_with_version(address, &bearer, Some(&session), call(), Some("2025-06-18"))
            .await
            .status,
        400
    );
    assert_eq!(
        post_with_version(address, &bearer, Some(&session), call(), None)
            .await
            .body["error"]["code"],
        -32002
    );
    assert_eq!(
        post_with_version(address, &bearer, Some(&session), initialized(), None)
            .await
            .status,
        202
    );
    assert_eq!(
        post(address, &bearer, Some(&session), initialized())
            .await
            .status,
        202
    );
    let list = post(
        address,
        &bearer,
        Some(&session),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
    )
    .await;
    assert_eq!(list.status, 200);
    assert_eq!(list.body["result"]["tools"][0]["name"], "fixture_read");

    assert_eq!(post(address, &other_bearer, None, init()).await.status, 401);
    assert_eq!(*pending.lock().unwrap(), [client, other]);
    assert!(auth.lock().unwrap().approve(other, Instant::now()));
    assert_eq!(
        post(address, &other_bearer, Some(&session), call())
            .await
            .status,
        404
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    for _ in 0..2 {
        let response = post(address, &bearer, Some(&session), call()).await;
        assert_eq!(response.status, 200);
        assert_eq!(response.body["result"]["content"][0]["text"], "fixture");
    }
    // DELETE is owner-scoped, not a device operation.
    assert_eq!(
        delete_session(address, &other_bearer, Some(&session), "").await,
        404
    );
    assert_eq!(delete_session(address, &bearer, None, "").await, 400);
    assert_eq!(
        delete_session(
            address,
            &bearer,
            Some(&session),
            "Origin: https://example.invalid\r\n"
        )
        .await,
        403
    );
    assert_eq!(
        delete_session(address, &bearer, Some(&session), "").await,
        204
    );
    assert_eq!(
        post(address, &bearer, Some(&session), call()).await.status,
        404
    );
    assert_eq!(
        delete_session(address, &bearer, Some(&session), "").await,
        404
    );
    for _ in 0..100 {
        let fresh = post(address, &bearer, None, init()).await;
        assert_eq!(fresh.status, 200);
        let id = fresh.session_id.unwrap();
        assert_eq!(delete_session(address, &bearer, Some(&id), "").await, 204);
    }
    assert_eq!(*pending.lock().unwrap(), [client, other]);
    assert!(auth.lock().unwrap().revoke(client));
    rpc.lock().unwrap().revoke_client(client);
    assert_eq!(
        post(address, &bearer, Some(&session), call()).await.status,
        401
    );
    assert_eq!(
        delete_session(address, &bearer, Some(&session), "").await,
        401
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    stop.send(()).unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn approved_token_survives_listener_restart_without_a_second_prompt() {
    async fn serve(
        auth: LocalAuth,
    ) -> (
        SocketAddr,
        Arc<Mutex<LocalAuth>>,
        Arc<AtomicUsize>,
        oneshot::Sender<()>,
        tokio::task::JoinHandle<()>,
    ) {
        let listener = Listener::bind(0).await.unwrap();
        let address = listener.local_addr().unwrap();
        let auth = Arc::new(Mutex::new(auth));
        let gate = auth.clone();
        let prompts = Arc::new(AtomicUsize::new(0));
        let count = prompts.clone();
        let (stop, stopped) = oneshot::channel();
        let rpc = Mutex::new(LocalRpc::default());
        let task = tokio::spawn(async move {
            listener
                .serve(
                    move |secret| match gate
                        .lock()
                        .unwrap()
                        .authorize(&format!("Bearer {secret}"), Instant::now())
                    {
                        Decision::Trusted(id) => Some(id),
                        Decision::FirstUse(_) => {
                            count.fetch_add(1, Ordering::SeqCst);
                            None
                        }
                        _ => None,
                    },
                    move |id, call| {
                        let reply = rpc.lock().unwrap().handle(
                            id,
                            call.session_id.as_deref(),
                            call.body,
                            Instant::now(),
                            &json!([]),
                            |_, _| unreachable!(),
                        );
                        std::future::ready(match reply.status {
                            200 | 202 => Ok(Reply {
                                body: reply.body,
                                session_id: reply.session_id,
                            }),
                            other => Err(StatusCode::from_u16(other).unwrap()),
                        })
                    },
                    stopped,
                )
                .await
                .unwrap();
        });
        (address, auth, prompts, stop, task)
    }

    let mut auth = LocalAuth::default();
    let (id, bearer) = auth.issue(Instant::now()).unwrap();
    let init = || {
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":VERSION,"capabilities":{},"clientInfo":{"name":"restart-fixture","version":"1"}
        }})
    };
    let (endpoint, state, prompts, stop, task) = serve(auth).await;
    assert_eq!(post(endpoint, &bearer, None, init()).await.status, 401);
    assert_eq!(prompts.load(Ordering::SeqCst), 1);
    assert!(state.lock().unwrap().approve(id, Instant::now()));
    let first = post(endpoint, &bearer, None, init()).await;
    assert_eq!(first.status, 200);
    let serialized =
        serde_json::to_vec(&state.lock().unwrap().records().collect::<Vec<_>>()).unwrap();
    stop.send(()).unwrap();
    task.await.unwrap();

    let auth =
        LocalAuth::from_records(serde_json::from_slice(&serialized).unwrap(), Instant::now())
            .unwrap();
    let (endpoint, state, prompts, stop, task) = serve(auth).await;
    let second = post(endpoint, &bearer, None, init()).await;
    assert_eq!(second.status, 200);
    assert_ne!(first.session_id, second.session_id);
    assert_eq!(prompts.load(Ordering::SeqCst), 0);
    assert!(state.lock().unwrap().revoke(id));
    assert_eq!(post(endpoint, &bearer, None, init()).await.status, 401);
    assert_eq!(prompts.load(Ordering::SeqCst), 0);
    stop.send(()).unwrap();
    task.await.unwrap();
}
