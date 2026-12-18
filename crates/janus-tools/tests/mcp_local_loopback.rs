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
    io::{AsyncReadExt, AsyncWriteExt},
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
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut conn = TcpStream::connect(address).await.unwrap();
        let body = payload.to_string();
        let session_header = session
            .map(|id| format!("Mcp-Session-Id: {id}\r\n"))
            .unwrap_or_default();
        let headers = format!(
            "POST /mcp HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nMcp-Protocol-Version: {VERSION}\r\nAccept: application/json, text/event-stream\r\nContent-Type: application/json\r\n{session_header}Content-Length: {}\r\n\r\n",
            bearer.expose(),
            body.len()
        );
        conn.write_all(headers.as_bytes()).await.unwrap();
        conn.write_all(body.as_bytes()).await.unwrap();
        let mut raw = String::new();
        conn.read_to_string(&mut raw).await.unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        HttpResponse {
            status: head.split_whitespace().nth(1).unwrap().parse().unwrap(),
            session_id: head.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                key.eq_ignore_ascii_case("mcp-session-id").then(|| value.trim().to_owned())
            }),
            body: if body.is_empty() { Value::Null } else { serde_json::from_str(body).unwrap() },
        }
    })
    .await
    .expect("loopback response before deadline")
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
    let session = {
        let reply = post(address, &bearer, None, init()).await;
        assert_eq!(reply.status, 200);
        assert_eq!(reply.body["result"]["protocolVersion"], VERSION);
        reply.session_id.unwrap()
    };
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
    assert_eq!(*pending.lock().unwrap(), [client, other]);
    assert!(auth.lock().unwrap().revoke(client));
    rpc.lock().unwrap().revoke_client(client);
    assert_eq!(
        post(address, &bearer, Some(&session), call()).await.status,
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
