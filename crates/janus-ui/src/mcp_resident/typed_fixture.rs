//! Actual loopback HTTP and typed service fixture; no GUI, physical devices,
//! real preferences, public hosts or persisted credentials.
use super::*;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener as StdTcpListener, UdpSocket},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Inbox = mpsc::Receiver<(ClientId, Call, oneshot::Sender<Result<Reply, StatusCode>>)>;

struct Fixture {
    resident: Resident,
    service: janus_services::AppService,
    events: std::sync::mpsc::Receiver<AppEvent>,
}

impl Fixture {
    fn pump(&mut self) {
        self.service.pump();
        while let Ok(event) = self.events.try_recv() {
            self.resident.observe(&event);
        }
    }
    fn dispatch(&mut self, client: ClientId, name: &str, mut args: Value) -> Value {
        let Some(owner) = self.resident.clients.iter().find(|c| c.id == client) else {
            return failure("Client has no local grants");
        };
        let mask = owner.direct;
        if matches!(
            name,
            "udp_open"
                | "modbus_tcp_open"
                | "modbus_rtu_open"
                | "modbus_tcp_write_open"
                | "modbus_rtu_write_open"
        ) {
            if !typed::allowed(self.resident.permissions, mask, name) {
                return failure("Typed capability disabled");
            }
            let Some(args) = args.as_object() else {
                return failure("Invalid arguments");
            };
            let Ok(target) = typed::target(name, args, false) else {
                return failure("Invalid typed target");
            };
            let group = Direct::tool(name).unwrap();
            return register_direct(
                &mut self.resident,
                &self.service,
                client,
                group,
                target,
                |_| Ok(None),
            );
        }
        if typed::simulator_handles(name) {
            let Some(remaining) = self
                .resident
                .grants
                .as_ref()
                .and_then(|g| g.lock().ok()?.trusted_remaining(client))
            else {
                return failure("Trust expired");
            };
            if !typed::allowed(self.resident.permissions, mask, name) {
                return failure("Simulator capability disabled");
            }
            let owner = self
                .resident
                .clients
                .iter_mut()
                .find(|c| c.id == client)
                .unwrap();
            return typed::simulator_execute(
                &mut owner.simulator,
                &mut owner.simulator_generation,
                &mut self.service,
                name,
                args.as_object().unwrap(),
                Instant::now() + remaining,
            );
        }
        if matches!(
            name,
            "connection_profiles" | "connection_poll" | "connection_close"
        ) {
            return connection_call(
                &mut self.resident,
                &mut self.service,
                client,
                name,
                args.as_object().unwrap(),
                |_| Ok(None),
            );
        }
        if name == "devices_list" {
            return output(
                json!({"devices":owner.devices.iter().map(|d|json!({"device":d.id,"transport":d.route.scope.domain()})).collect::<Vec<_>>() }),
            );
        }
        let Some(args_object) = args.as_object_mut() else {
            return failure("Invalid arguments");
        };
        let Some(id) = args_object
            .remove("device")
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
        else {
            return failure("Invalid device");
        };
        let active = typed_active_guard(
            self.resident.grants.clone(),
            self.resident.binding_cycle.clone(),
            client,
            name == "modbus_prepare_write",
        );
        let owner = self
            .resident
            .clients
            .iter_mut()
            .find(|c| c.id == client)
            .unwrap();
        let Some(device) = owner.devices.iter_mut().find(|d| d.id == id) else {
            return failure("Invalid device");
        };
        if typed::handles(name) {
            if !typed::allowed(self.resident.permissions, mask, name) {
                return failure("Typed capability disabled");
            }
            typed_for_device(
                &owner.profiles,
                device.id,
                &mut device.route,
                &mut self.service,
                client,
                name,
                args_object,
                active,
            )
        } else {
            execute_bound(&mut device.route, &mut self.service, client, name, args)
        }
    }
    fn rpc(&mut self, client: ClientId, call: Call) -> Result<Reply, StatusCode> {
        self.pump();
        if !self
            .resident
            .grants
            .as_ref()
            .unwrap()
            .lock()
            .unwrap()
            .is_trusted(client)
        {
            return Err(StatusCode::UNAUTHORIZED);
        }
        let direct = self
            .resident
            .clients
            .iter()
            .find(|c| c.id == client)
            .map_or(0, |c| c.direct);
        let manifest = tools_for(self.resident.permissions, direct);
        let mut rpc = std::mem::take(&mut self.resident.rpc);
        let reply = rpc.handle(
            client,
            call.session_id.as_deref(),
            call.body,
            Instant::now(),
            &manifest,
            |name, args| self.dispatch(client, name, args),
        );
        self.resident.rpc = rpc;
        let code = StatusCode::from_u16(reply.status).unwrap();
        if code.is_success() {
            Ok(Reply {
                body: reply.body,
                session_id: reply.session_id,
            })
        } else {
            Err(code)
        }
    }
}

struct HttpClient {
    addr: SocketAddr,
    token: String,
    session: Option<String>,
}

impl HttpClient {
    async fn request(&self, value: Value) -> (u16, Option<String>, Value) {
        let data = value.to_string();
        let session = self
            .session
            .as_ref()
            .map(|s| format!("Mcp-Session-Id: {s}\r\n"))
            .unwrap_or_default();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nConnection: close\r\n{session}Content-Length: {}\r\n\r\n{data}",
            self.addr,
            self.token,
            data.len()
        );
        let mut socket = tokio::net::TcpStream::connect(self.addr).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut response = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), socket.read_to_end(&mut response))
            .await
            .unwrap()
            .unwrap();
        let text = String::from_utf8(response).unwrap();
        let (headers, body) = text.split_once("\r\n\r\n").unwrap();
        let status = headers
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        let session = headers.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("mcp-session-id")
                .then(|| value.trim().to_owned())
        });
        (
            status,
            session,
            serde_json::from_str(body).unwrap_or(Value::Null),
        )
    }
    async fn exchange(
        &self,
        fixture: &mut Fixture,
        inbox: &mut Inbox,
        value: Value,
    ) -> (u16, Option<String>, Value) {
        let request = self.request(value);
        tokio::pin!(request);
        loop {
            tokio::select! {
                reply=&mut request=>return reply,
                call=inbox.recv()=>{
                    let (client,call,tx)=call.unwrap();
                    let _=tx.send(fixture.rpc(client,call));
                }
            }
        }
    }
    async fn init(&mut self, fixture: &mut Fixture, inbox: &mut Inbox) {
        let (status,session,_)=self.exchange(fixture,inbox,json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}})).await;
        assert_eq!(status, 200, "authenticated HTTP RPC failed");
        self.session = session;
        assert!(self.session.is_some());
        let (status, _, _) = self
            .exchange(
                fixture,
                inbox,
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            )
            .await;
        assert_eq!(status, 202);
    }
    async fn call(
        &self,
        fixture: &mut Fixture,
        inbox: &mut Inbox,
        name: &str,
        args: Value,
    ) -> Value {
        let (status,_,response)=self.exchange(fixture,inbox,json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":name,"arguments":args}})).await;
        assert_eq!(status, 200, "authenticated HTTP RPC failed");
        response
    }
    async fn open(&self, f: &mut Fixture, inbox: &mut Inbox, name: &str, args: Value) -> Value {
        let profile = body(self.call(f, inbox, name, args).await)["profile"]
            .as_u64()
            .unwrap();
        for _ in 0..150 {
            let value = body(
                self.call(f, inbox, "connection_poll", json!({"profile":profile}))
                    .await,
            );
            if value["status"] == "connected" {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("typed connection never opened")
    }
}
fn body(response: Value) -> Value {
    assert!(!response.get("error").is_some_and(|v| !v.is_null()));
    let result = &response["result"];
    assert_ne!(result["isError"], true);
    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
}
fn denied(response: &Value) -> bool {
    response.get("error").is_some_and(|v| !v.is_null()) || response["result"]["isError"] == true
}

#[test]
fn http_two_owners_typed_modbus_udp_and_exact_revocation() {
    http_two_owners_typed_modbus_udp_lifecycle(false);
}

#[test]
fn http_two_owners_typed_modbus_udp_and_exact_wall_expiry_without_render() {
    http_two_owners_typed_modbus_udp_lifecycle(true);
}

fn http_two_owners_typed_modbus_udp_lifecycle(fake_expiry: bool) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let now=Instant::now();
        let mut auth=LocalAuth::default();
        let (a,ta)=auth.issue(now).unwrap();
        let (b,tb)=auth.issue(now).unwrap();
        for (id,token) in [(a,&ta),(b,&tb)] {
            assert_eq!(auth.authorize(&format!("Bearer {}",token.expose()),now),Decision::FirstUse(id));
            assert!(auth.approve(id,now));
            assert!(auth.is_trusted(id), "fixture invitation not trusted");
        }
        // Keep both credentials valid for the actual local HTTP listener, but
        // make A's exact scheduler expiry earlier than B's in fake-wall mode.
        // No system clock change; only the background lifecycle receives fake time.
        let approved=janus_core::time::try_unix_now_ms().unwrap()-1000;
        let expiry=approved+15*24*60*60*1000;
        if fake_expiry {
            let records=auth.records().map(|record|{
                let mut encoded=serde_json::to_value(record).unwrap();
                encoded["approved_unix_ms"]=json!(approved+if record.id()==a {0} else {1000});
                serde_json::from_value(encoded).unwrap()
            }).collect();
            auth=LocalAuth::from_records(records,now).unwrap();
        }
        let auth=Arc::new(Mutex::new(auth));
        let listener=Listener::bind(0).await.unwrap();
        let addr=listener.local_addr().unwrap();
        let (sender,mut inbox)=mpsc::channel(8);
        let (stop,done)=oneshot::channel();
        let http_auth=auth.clone();
        let server=tokio::spawn(listener.serve(move |bearer| {
            match http_auth.lock().ok()?.authorize(&format!("Bearer {bearer}"),Instant::now()) {
                Decision::Trusted(id)=>Some(id),_=>None
            }
        },move |client,call| {
            let sender=sender.clone();
            async move {
                let (tx,rx)=oneshot::channel();
                sender.send((client,call,tx)).await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
                rx.await.map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?
            }
        },done));
        let mut resident=Resident::default();
        resident.permissions=Permissions{udp:true,modbus_read:true,modbus_write:true,modbus_simulator:true,..Level::Advanced.permissions()};
        resident.grants=Some(auth.clone());
        resident.admit_client(a);resident.admit_client(b);
        for owner in &mut resident.clients {
            owner.direct=Direct::Receive.bit()|Direct::Send.bit()|Direct::Udp.bit()|Direct::ModbusRead.bit()|Direct::Tcp.bit()|Direct::ModbusWrite.bit()|Direct::ModbusSimulator.bit();
        }
        let service=janus_services::AppService::with_mode(ServiceMode::Hardware);
        let events=service.subscribe(janus_services::EventFilter::all());
        let mut fixture=Fixture{resident,service,events};
        let mut c1=HttpClient{addr,token:ta.expose().to_owned(),session:None};
        let mut c2=HttpClient{addr,token:tb.expose().to_owned(),session:None};
        c1.init(&mut fixture,&mut inbox).await;c2.init(&mut fixture,&mut inbox).await;
        let sim=body(c1.call(&mut fixture,&mut inbox,"modbus_simulator_start",json!({})).await);
        let sid=sim["simulator"].as_u64().unwrap();
        assert_eq!(sim["allow_writes"],false);
        let endpoint:SocketAddr=sim["endpoint"].as_str().unwrap().parse().unwrap();
        assert!(endpoint.ip().is_loopback());
        assert!(denied(&c2.call(&mut fixture,&mut inbox,"modbus_simulator_status",json!({"simulator":sid})).await));
        assert!(denied(&c1.call(&mut fixture,&mut inbox,"modbus_simulator_start",json!({"allow_writes":true})).await));
        assert!(denied(&c2.call(&mut fixture,&mut inbox,"modbus_simulator_stop",json!({"simulator":sid})).await));
        let _=body(c1.call(&mut fixture,&mut inbox,"modbus_simulator_set_local",json!({"simulator":sid,"table":"holding_registers","address":0,"value":11})).await);
        let opened=c1.open(&mut fixture,&mut inbox,"modbus_tcp_write_open",json!({"host":"127.0.0.1","port":endpoint.port()})).await;
        let wd=opened["device"].as_u64().unwrap();
        assert!(denied(&c1.call(&mut fixture,&mut inbox,"tcp_send",json!({"device":wd,"hex":"01"})).await));
        let pending=body(c1.call(&mut fixture,&mut inbox,"modbus_prepare_write",json!({"device":wd,"unit":1,"function":6,"address":0,"values":[22]})).await);
        let ticket=pending["ticket"].as_u64().unwrap();
        assert!(denied(&c2.call(&mut fixture,&mut inbox,"modbus_write_status",json!({"device":wd,"ticket":ticket})).await));
        assert!(denied(&c1.call(&mut fixture,&mut inbox,"modbus_confirm_write",json!({"device":wd,"ticket":ticket})).await));
        let cells=body(c1.call(&mut fixture,&mut inbox,"modbus_simulator_page",json!({"simulator":sid,"table":"holding_registers","start":0,"count":1})).await);
        assert_eq!(cells["values"],json!([11]));
        fixture.service.modbus_simulator_set_network_writes(true).unwrap();
        // Unrelated client's permission toggle changes the global binding cycle
        // but cannot cancel A's exact long-lived write approval.
        fixture.resident.editing=Some(b);
        fixture.resident.toggle_direct(b,Direct::ModbusWrite);
        assert!(fixture.service.modbus_remote_pending_writes().iter().any(|p|p.id==ticket));
        fixture.service.modbus_confirm_remote_write(ticket).unwrap();
        fixture.resident.toggle_direct(b,Direct::ModbusWrite);
        let mut matched=false;
        for _ in 0..100 {
            let status=body(c1.call(&mut fixture,&mut inbox,"modbus_write_status",json!({"device":wd,"ticket":ticket})).await);
            if status["phase"]=="matched"{matched=true;break}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(matched);
        let cells=body(c1.call(&mut fixture,&mut inbox,"modbus_simulator_page",json!({"simulator":sid,"table":"holding_registers","start":0,"count":1})).await);
        assert_eq!(cells["values"],json!([22]));
        assert!(fixture.service.modbus_confirm_remote_write(ticket).is_err());
        let read=body(c1.call(&mut fixture,&mut inbox,"modbus_read",json!({"device":wd,"unit":1,"function":3,"address":0,"quantity":1})).await);
        let request=read["queued"].as_u64().unwrap();
        let mut read_matched=false;
        for _ in 0..100 {
            let status=body(c1.call(&mut fixture,&mut inbox,"modbus_status",json!({"device":wd,"request_id":request})).await);
            if status["phase"]=="matched" {read_matched=true;assert_eq!(status["reply"]["registers"],json!([22]));break}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(read_matched);
        let prior=body(c1.call(&mut fixture,&mut inbox,"modbus_write_status",json!({"device":wd,"ticket":ticket})).await);
        assert_eq!(prior["status"],"submitted");
        assert_eq!(prior["phase"],"outcome_unknown");

        // Table-driven FC05, FC0F and FC10 on the same actual TCP connection.
        // The three fixtures include adjacent sentinel addresses so a partial or
        // off-by-one update is caught by an exact readback of the whole region.
        for (fc,table,values,before,after) in [
            (5,"coils",json!([true]),json!([true,false,true]),json!([true,true,true])),
            (15,"coils",json!([true,false,true]),json!([true,false,true,false,true]),json!([true,true,false,true,true])),
            (16,"holding_registers",json!([0,65535,42]),json!([91,11,12,13,92]),json!([91,0,65535,42,92])),
        ] {
            let before_values=before.as_array().unwrap();
            for (offset,value) in before_values.iter().enumerate() {
                let _=body(c1.call(&mut fixture,&mut inbox,"modbus_simulator_set_local",json!({"simulator":sid,"table":table,"address":10+offset,"value":value})).await);
            }
            let prepared=body(c1.call(&mut fixture,&mut inbox,"modbus_prepare_write",json!({"device":wd,"unit":1,"function":fc,"address":11,"values":values})).await);
            let id=prepared["ticket"].as_u64().unwrap();
            let cells=body(c1.call(&mut fixture,&mut inbox,"modbus_simulator_page",json!({"simulator":sid,"table":table,"start":10,"count":before_values.len()})).await);
            assert_eq!(cells["values"],before,"FC{fc} changed memory before confirmation");
            fixture.service.modbus_confirm_remote_write(id).unwrap();
            let mut matched=false;
            for _ in 0..100 {
                let status=body(c1.call(&mut fixture,&mut inbox,"modbus_write_status",json!({"device":wd,"ticket":id})).await);
                if status["phase"]=="matched"{matched=true;break}
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert!(matched,"FC{fc} did not match");
            let page=body(c1.call(&mut fixture,&mut inbox,"modbus_simulator_page",json!({"simulator":sid,"table":table,"start":10,"count":before_values.len()})).await);
            assert_eq!(page["values"],after,"FC{fc} wrong exact region");
            assert!(fixture.service.modbus_confirm_remote_write(id).is_err());
        }
        let cancelled=body(c1.call(&mut fixture,&mut inbox,"modbus_prepare_write",json!({"device":wd,"unit":1,"function":6,"address":0,"values":[33]})).await);
        let cancelled=cancelled["ticket"].as_u64().unwrap();
        let _=body(c1.call(&mut fixture,&mut inbox,"modbus_cancel_write",json!({"device":wd,"ticket":cancelled})).await);
        assert!(fixture.service.modbus_confirm_remote_write(cancelled).is_err());
        let udp=UdpSocket::bind("127.0.0.1:0").unwrap();
        udp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let opened=c1.open(&mut fixture,&mut inbox,"udp_open",json!({"mode":"fixed_peer","bind":"127.0.0.1:0","peer":udp.local_addr().unwrap().to_string()})).await;
        let device=opened["device"].as_u64().unwrap();
        let local:SocketAddr=opened["local"].as_str().unwrap().parse().unwrap();
        assert!(denied(&c2.call(&mut fixture,&mut inbox,"udp_read",json!({"device":device})).await));
        assert!(denied(&c1.call(&mut fixture,&mut inbox,"tcp_send",json!({"device":device,"hex":"01"})).await));
        let stranger=UdpSocket::bind("127.0.0.1:0").unwrap();
        stranger.send_to(b"wrong",local).unwrap();
        udp.send_to(&[],local).unwrap();
        udp.send_to(&vec![7;MAX_BYTES+1],local).unwrap();
        let mut data=Vec::new();
        for _ in 0..100 {
            let v=body(c1.call(&mut fixture,&mut inbox,"udp_read",json!({"device":device})).await);
            if !v["packet"].is_null(){data.push(v["packet"].clone());}
            if data.len()==2{break}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(data.len(),2);
        assert_eq!(data[0]["hex"],"");
        assert_eq!(data[0]["source"],udp.local_addr().unwrap().to_string());
        assert_eq!(data[1]["omitted"],true);
        assert_eq!(data[1]["length"],MAX_BYTES+1);
        assert!(data[1].get("hex").is_none());
        let sent=body(c1.call(&mut fixture,&mut inbox,"udp_send",json!({"device":device,"hex":""})).await);
        let id=sent["queued"].as_u64().unwrap();
        assert_eq!(udp.recv_from(&mut [0u8;1]).unwrap(),(0,local));
        let mut acknowledged=false;
        for _ in 0..100 {
            let status=body(c1.call(&mut fixture,&mut inbox,"udp_poll",json!({"device":device,"id":id})).await);
            if status["status"]=="completed"{acknowledged=true;break}
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(acknowledged,"local UDP ACK missing");
        assert!(denied(&c1.call(&mut fixture,&mut inbox,"udp_send",json!({"device":device,"hex":"01","peer":stranger.local_addr().unwrap().to_string()})).await));

        let listener=StdTcpListener::bind("127.0.0.1:0").unwrap();
        let port=listener.local_addr().unwrap().port();
        let (finish_peer,wait_peer)=std::sync::mpsc::channel();
        let peer=std::thread::spawn(move||{
            let (mut stream,_)=listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            for (fc, value) in [(1_u8,vec![1_u8,1]),(4,vec![2,0x12,0x34])] {
                let mut request=[0u8;12]; stream.read_exact(&mut request).unwrap();
                assert_eq!(request[7],fc);
                let mut reply=vec![request[0],request[1],0,0,0,(value.len()+2) as u8,request[6],fc];
                reply.extend(value);
                stream.write_all(&reply).unwrap();
            }
            let _=wait_peer.recv_timeout(Duration::from_secs(5));
        });
        let opened=c2.open(&mut fixture,&mut inbox,"modbus_tcp_open",json!({"host":"127.0.0.1","port":port})).await;
        let md=opened["device"].as_u64().unwrap();
        assert!(denied(&c1.call(&mut fixture,&mut inbox,"modbus_read",json!({"device":md,"unit":1,"function":1,"address":0,"quantity":1})).await));
        assert!(denied(&c2.call(&mut fixture,&mut inbox,"tcp_send",json!({"device":md,"hex":"01"})).await));

        let preclaim=StdTcpListener::bind("127.0.0.1:0").unwrap();
        let pre=c1.open(&mut fixture,&mut inbox,"modbus_tcp_write_open",json!({"host":"127.0.0.1","port":preclaim.local_addr().unwrap().port()})).await;
        let pre_id=pre["device"].as_u64().unwrap();
        let (mut silent,_)=preclaim.accept().unwrap();
        silent.set_nonblocking(true).unwrap();
        let key_a=fixture.resident.clients[0].devices.iter().find(|d|u64::from(d.id)==pre_id).unwrap().route.binding.unwrap();
        let key_b=fixture.resident.clients[1].devices.iter().find(|d|u64::from(d.id)==md).unwrap().route.binding.unwrap();
        assert!(fixture.service.is_typed_lua_session(key_a));
        let staged=body(c1.call(&mut fixture,&mut inbox,"modbus_prepare_write",json!({"device":pre_id,"unit":1,"function":6,"address":0,"values":[77]})).await);
        let staged=staged["ticket"].as_u64().unwrap();
        assert!(fixture.service.modbus_remote_pending_writes().iter().any(|p|p.id==staged));
        if fake_expiry {
            fixture.resident.expire_pending_connections_at(Some(expiry-1));
            assert!(fixture.service.modbus_remote_pending_writes().iter().any(|p|p.id==staged));
            fixture.resident.expire_pending_connections_at(Some(expiry));
            assert!(!auth.lock().unwrap().is_trusted_at(a,Some(expiry)));
            assert!(auth.lock().unwrap().is_trusted_at(b,Some(expiry)));
        } else {
            auth.lock().unwrap().revoke(a);
            fixture.resident.expire_pending_connections();
            assert!(!auth.lock().unwrap().is_trusted(a), "owner A still trusted after revoke");
        }
        assert!(fixture.service.modbus_confirm_remote_write(staged).is_err(),"retired ticket queued a write");
        assert!(fixture.service.modbus_remote_pending_writes().iter().all(|p|p.id!=staged));
        let retired = fixture.resident.clients.iter().find(|c| c.id == a).unwrap();
        assert!(retired.simulator.is_none());
        assert!(retired.profiles.is_empty() && retired.devices.is_empty(), "revoked owner routes remain");
        assert!(!fixture.resident.rpc.has_client_sessions(a), "revoked owner RPC session remains");
        assert!(fixture.service.live_session(key_b).is_some(), "foreign owner lost during revoke");
        if !fake_expiry {
            let (status,_,_)=c1.exchange(&mut fixture,&mut inbox,json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"modbus_read","arguments":{"device":pre_id,"unit":1,"function":1,"address":0,"quantity":1}}})).await;
            assert_eq!(status,401,"revoked owner must not admit a new Modbus read");
        }
        // TCP reader shutdown can take its 2-second Windows IO timeout.
        // Match AppService's existing independent close fixture deadline.
        let close_deadline = Instant::now() + Duration::from_secs(5);
        while fixture.service.session_key(key_a.session_id) == Some(key_a) {
            assert!(Instant::now() < close_deadline, "revoked typed transport did not retire within 5s");
            fixture.pump();
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(fixture.service.live_session(key_a).is_none());
        assert!(fixture.service.live_session(key_b).is_some());
        silent.set_nonblocking(false).unwrap();
        silent.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(silent.read(&mut [0;1]).unwrap(),0,"preclaim must not emit bytes");
        assert!(denied(&c2.call(&mut fixture,&mut inbox,"modbus_status",json!({"device":pre_id,"request_id":1})).await));
        if !fake_expiry {
            let (status,_,_)=c1.exchange(&mut fixture,&mut inbox,json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})).await;
            assert_eq!(status,401);
        }
        // The simulator worker observes the revoked owner directly. This raw HTTP
        // fixture has no GPUI background entity tick, so first prove actual
        // listener shutdown without calling modbus_tick, then run the same
        // periodic service retirement used by the real GUI/tray scheduler.
        let sim_until=Instant::now()+Duration::from_secs(2);
        while std::net::TcpStream::connect_timeout(&endpoint,Duration::from_millis(100)).is_ok() {
            assert!(Instant::now()<sim_until,"retired simulator still accepting");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        fixture.service.modbus_tick(Instant::now());
        assert!(fixture.service.modbus_simulator_status().is_none());

        for function in [1,4] {
            let read=body(c2.call(&mut fixture,&mut inbox,"modbus_read",json!({"device":md,"unit":1,"function":function,"address":0,"quantity":1})).await);
            let id=read["queued"].as_u64().unwrap();
            let mut matched=None;
            for _ in 0..100 {
                let status=body(c2.call(&mut fixture,&mut inbox,"modbus_status",json!({"device":md,"request_id":id})).await);
                if status["phase"]=="matched" {matched=Some(status);break}
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let matched=matched.expect("Modbus response not matched");
            if function==1 {assert_eq!(matched["reply"]["bits"],json!([true]))}else{assert_eq!(matched["reply"]["registers"],json!([0x1234]))}
        }
        finish_peer.send(()).unwrap();
        peer.join().unwrap();
        stop.send(()).unwrap(); server.await.unwrap().unwrap();
    });
}
