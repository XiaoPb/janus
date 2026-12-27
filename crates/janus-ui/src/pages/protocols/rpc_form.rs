use super::*;
use janus_services::GhRpcCommand;

fn stage_allowed(row: &str, count: Option<usize>) -> bool {
    match row {
        "download" => count != Some(0),
        "reg_list" => matches!(count, Some(0..=299)),
        _ => count.is_none(),
    }
}
pub(super) fn allowed(
    q: &Queries,
    r: &CommandRow,
    p: &Profile,
    gate: bool,
    count: Option<usize>,
) -> bool {
    gate && stage_allowed(&r.id, count)
        && p.protocol == "gh-rpc"
        && ((r.state == RowState::Preview
            && r.capability.as_deref() == Some("gh3036.version")
            && q.eligible(r, p))
            || (r.state == RowState::RpcAction
                && p.commands
                    .iter()
                    .any(|spec| Some(&spec.id) == r.capability.as_ref())))
}

pub(super) fn draft(
    q: &Queries,
    r: &CommandRow,
    en: bool,
    cx: &Context<JanusApp>,
    count: Option<usize>,
    resolve: impl FnOnce(&[u8]) -> Option<u32>,
) -> Result<GhRpcCommand, String> {
    let invalid = || {
        tr(
            en,
            "请检查参数范围或功能选择",
            "Check the value range and function selection",
        )
    };
    let text = |name: &str| {
        q.inputs
            .get(&format!("{}.{}", r.id, name))
            .map(|i| i.read(cx).value().to_string())
            .unwrap_or_default()
    };
    let word = |name: &str| register_form::word(&text(name)).ok_or_else(invalid);
    let option = |name: &str| {
        r.controls
            .iter()
            .find(|c| c.id == name)
            .and_then(|c| {
                q.choice(r, c)
                    .filter(|n| c.options.iter().any(|o| o.value == *n))
            })
            .and_then(|n| u8::try_from(n).ok())
            .ok_or_else(invalid)
    };
    Ok(match r.id.as_str() {
        "download" if count.is_none() => GhRpcCommand::DownloadBegin,
        "download" if matches!(count, Some(1..=300)) => GhRpcCommand::DownloadEnd,
        "reg_list" => GhRpcCommand::RegList {
            regs: device_form::batch(&text("regs"))
                .filter(|v| {
                    count.is_some_and(|n| n + v.len() <= 300) && v.iter().all(|(a, _)| *a < 0xfffe)
                })
                .ok_or_else(|| {
                    tr(
                        en,
                        "每批 1–50 组，总计最多 300 组；地址须小于 FFFE。",
                        "Use 1–50 pairs, total up to 300. Addresses must be below FFFE.",
                    )
                })?,
        },
        "version" => GhRpcCommand::Version {
            kind: option("kind")?,
        },
        "work_mode" => GhRpcCommand::WorkMode {
            mode: match option("work_mode")? {
                mode @ (0 | 2) => mode,
                _ => return Err(invalid()),
            },
        },
        "reg_read" => GhRpcCommand::RegRead {
            addr: word("reg_addr")?,
            count: text("read_len")
                .trim()
                .parse::<u8>()
                .ok()
                .filter(|n| (1..=200).contains(n))
                .ok_or_else(invalid)?,
        },
        "reg_write" => GhRpcCommand::RegWrite {
            regs: vec![(word("reg_addr")?, word("reg_val")?)],
        },
        "link_status" => GhRpcCommand::LinkStatus {
            kind: option("link_type")?,
        },
        "factory_get" => GhRpcCommand::FactoryGet {
            mode: option("test_mode")?,
        },
        "factory_set" => GhRpcCommand::FactorySet {
            mode: option("test_mode")?,
        },
        "chip_ctrl" => GhRpcCommand::ChipCtrl {
            ctrl: option("ctrl_type")?,
        },
        "switch" => GhRpcCommand::Switch {
            mask: resolve(
                q.functions
                    .get("switch.target_func_mode")
                    .ok_or_else(invalid)?,
            )
            .filter(|v| *v != 0)
            .ok_or_else(invalid)?,
            on: option("ctrl_type")? == 0,
        },
        _ => return Err(invalid()),
    })
}
pub(super) fn confirm_work_mode(
    app: &mut JanusApp,
    id: u64,
    r: &'static CommandRow,
    ticket: TypedPreview,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let Some(tab) = app
        .protocol_panel
        .live
        .desk
        .current()
        .filter(|t| t.id == id && t.lease.binding == ticket.binding())
    else {
        return;
    };
    let lease = tab.lease.clone();
    let Some(c) = r.controls.first() else { return };
    let Some(choice) = c
        .options
        .iter()
        .find(|v| Some(v.value) == tab.queries.choice(r, c))
    else {
        return;
    };
    let en = app.language == Language::English;
    let detail = format!(
        "{} · {}",
        tab.title(app.language),
        tr(en, &choice.label, &choice.label_en)
    );
    let handle = window.window_handle();
    let prompt = window.prompt(
        crate::gpui::PromptLevel::Info,
        if en {
            "Switch work mode"
        } else {
            "切换工作模式"
        },
        Some(&detail),
        &[
            if en { "Cancel" } else { "取消" },
            if en { "Switch" } else { "切换" },
        ],
        cx,
    );
    cx.spawn(async move |this, cx| {
        if !matches!(prompt.await, Ok(1)) {
            return;
        }
        let _ = this.update(cx, |app, cx| {
            if app.route != Route::Protocols
                || !lease.valid(app)
                || !app.protocol_panel.live.desk.current().is_some_and(|t| {
                    t.id == id
                        && t.lease == lease
                        && t.queries.focus == Some(r.id.as_str())
                        && t.queries.choice(r, c) == Some(choice.value)
                        && current(t).is_some_and(|p| p.rows.iter().any(|row| std::ptr::eq(row, r)))
                })
            {
                return;
            }
            submit(app, id, r, ticket, handle);
            cx.notify()
        });
    })
    .detach();
}
pub(super) fn output(row: &str, bytes: &[u8], en: bool) -> Option<String> {
    match (row, bytes) {
        ("link_status", [0]) => Some(tr(en, "芯片 ID 匹配", "Chip ID matched")),
        ("link_status", [1]) => Some(tr(en, "芯片 ID 不匹配", "Chip ID mismatch")),
        ("factory_get", []) => Some(tr(en, "未完成", "Not ready")),
        ("reg_read" | "factory_get", data) if !data.is_empty() && data.len().is_multiple_of(2) => {
            Some(
                data.as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| {
                        let n = u16::from_le_bytes(*b);
                        if row == "reg_read" {
                            format!("0x{n:04X}")
                        } else {
                            n.to_string()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(", "),
            )
        }
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "fixture-driver")]
    #[gpui_kit::test]
    fn rpc_register_zero_after_empty_fin_and_timeout(cx: &mut gpui_kit::TestAppContext) {
        use janus_services::{AppService, ServiceMode};
        use std::{
            io::{Read, Write},
            net::TcpListener,
            time::{Duration, Instant},
        };
        struct Probe(Entity<JanusApp>);
        impl gpui_kit::Render for Probe {
            fn render(
                &mut self,
                _: &mut Window,
                _: &mut Context<Self>,
            ) -> impl gpui_kit::IntoElement {
                div()
            }
        }
        let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        cx.update(|cx| gpui_kit::init(cx));
        let (probe, visual) = cx.add_window_view(|win, cx| {
            Probe(cx.new(|cx| {
                JanusApp::new(
                    win,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            }))
        });
        let owner = visual.update(|_, cx| probe.read(cx).0.clone());
        visual.update(|win, cx| {
            owner.update(cx, |app, cx| {
                app.service = AppService::new();
                app.goto(Route::Protocols);
                let id = app
                    .service
                    .connect_tcp(server.local_addr().unwrap())
                    .unwrap();
                let (mut peer, _) = server.accept().unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let b = app
                    .service
                    .bind_protocol(app.service.stream_binding(id).unwrap(), "gh-rpc", 1, None)
                    .unwrap();
                let lease = Lease::read(app, b).unwrap();
                let desk = &mut app.protocol_panel.live.desk;
                desk.open(lease, None);
                let id = desk.current().unwrap().id;
                let schema = command_schema::builtin("gh-rpc").unwrap();
                let find = |row: &str| {
                    schema
                        .pages
                        .iter()
                        .flat_map(|p| &p.rows)
                        .find(|r| r.id == row)
                        .unwrap()
                };
                let tab = desk.lookup(id).unwrap();
                tab.queries.select_page(
                    schema
                        .pages
                        .iter()
                        .position(|p| p.id == "registers")
                        .unwrap(),
                );
                initialize(tab, win, cx);
                let send = |app: &mut JanusApp, cmd: GhRpcCommand| {
                    let ticket = app.service.prepare_gh_rpc(b, &cmd).unwrap();
                    app.service.submit_typed(ticket).unwrap();
                };
                let wait = |app: &mut JanusApp, expected: TypedPhase| {
                    let until = Instant::now() + Duration::from_secs(4);
                    loop {
                        app.service.pump();
                        let status = app.service.typed_status(b).unwrap();
                        if status.phase == expected {
                            // The service enforces a 100 ms minimum TX interval.
                            std::thread::sleep(Duration::from_millis(110));
                            return status;
                        }
                        assert!(Instant::now() < until, "{status:?}");
                        std::thread::sleep(Duration::from_millis(3));
                    }
                };
                let mut fg = [0u8; 17];
                send(app, GhRpcCommand::FactoryGet { mode: 4 });
                peer.read_exact(&mut fg).unwrap();
                peer.write_all(&[
                    0xaa, 0x11, 0x0b, 0x9e, 9, 0x46, 0x5f, 0x47, 0x65, 0x74, 0x4d, 0x6f, 0x64,
                    0x65, 0xf1,
                ])
                .unwrap();
                assert_eq!(wait(app, TypedPhase::Matched).value, Some(vec![]));
                for address in ["0", "0x0000"] {
                    let q = &app.protocol_panel.live.desk.current().unwrap().queries;
                    q.inputs["reg_read.reg_addr"].update(cx, |i, cx| i.set_value(address, win, cx));
                    assert_eq!(
                        q.inputs["reg_read.read_len"].read(cx).value().to_string(),
                        "1"
                    );
                    assert_eq!(
                        draft(q, find("reg_read"), true, cx, None, |_| None).unwrap(),
                        GhRpcCommand::RegRead { addr: 0, count: 1 }
                    );
                    activate(app, id, b, find("reg_read"), win, cx);
                    let mut tx = [0u8; 30];
                    peer.read_exact(&mut tx).unwrap();
                    assert_eq!(&tx[21..29], &[0x21, 0, 0, 0x6a, 1, 0, 0, 0][..]);
                    peer.write_all(&[
                        0xaa, 0x11, 0x16, 0x9e, 0x10, 0x47, 0x48, 0x33, 0x58, 0x5f, 0x52, 0x65,
                        0x67, 0x73, 0x52, 0x65, 0x61, 0x64, 0x43, 0x6d, 0x64, 0x65, 1, 0x4a, 0x4b,
                        0x43,
                    ])
                    .unwrap();
                    let status = wait(app, TypedPhase::Matched);
                    let row = find("reg_read");
                    let q = &app.protocol_panel.live.desk.current().unwrap().queries;
                    assert_eq!(
                        readout(q, row, &row.controls[2], Some(&status), "gh-rpc", true).as_deref(),
                        Some("0x4B4A")
                    );
                }
                send(app, GhRpcCommand::FactoryGet { mode: 8 });
                peer.read_exact(&mut fg).unwrap();
                wait(app, TypedPhase::TimedOut);
                assert!(
                    app.service
                        .prepare_gh_rpc(b, &GhRpcCommand::RegRead { addr: 0, count: 1 })
                        .is_err()
                );
            })
        });
    }
    #[test]
    fn rpc_work_mode_and_no_result_are_explicit() {
        let s = command_schema::builtin("gh-rpc").unwrap();
        let row = s
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .find(|r| r.id == "work_mode")
            .unwrap();
        let p = janus_services::profile::builtin("gh-rpc").unwrap();
        let q = Queries::default();
        assert!(allowed(&q, row, &p, true, None));
        assert!(!allowed(&q, row, &p, false, None));
        assert!(!allowed(&q, row, &p, true, Some(1)));
        assert_eq!(
            output("factory_get", &[], true).as_deref(),
            Some("Not ready")
        );
        assert_eq!(output("factory_get", &[], false).as_deref(), Some("未完成"));
        assert_eq!(output("factory_get", &[0, 0], true).as_deref(), Some("0"));
        assert_eq!(
            output("factory_get", &[0xaa; 32], true)
                .unwrap()
                .split(", ")
                .count(),
            16
        );
    }
    #[test]
    fn rpc_pairs_only_no_cross_profile_reuse() {
        let schema = command_schema::builtin("gh-rpc").unwrap();
        let mut p = janus_services::profile::builtin("gh-rpc").unwrap();
        let q = Queries::default();
        let rows: Vec<_> = schema
            .pages
            .iter()
            .flat_map(|p| &p.rows)
            .filter(|r| allowed(&q, r, &p, true, None))
            .collect();
        assert_eq!(rows.len(), 10);
        assert!(!stage_allowed("download", Some(0)));
        assert!(stage_allowed("download", Some(300)));
        assert!(stage_allowed("reg_list", Some(0)));
        assert!(!stage_allowed("reg_list", Some(300)));
        assert!(!stage_allowed("version", Some(1)));
        assert!(rows.iter().all(|r| !allowed(&q, r, &p, false, None)));
        p.commands.clear();
        assert!(rows.iter().all(|r| !allowed(&q, r, &p, true, None)));
    }
    #[test]
    fn rpc_returns_are_typed() {
        assert_eq!(
            output("reg_read", &[0x34, 0x12], true).as_deref(),
            Some("0x1234")
        );
        assert_eq!(output("factory_get", &[40, 0], true).as_deref(), Some("40"));
        assert!(output("reg_read", &[1], true).is_none());
        assert!(output("link_status", &[2], true).is_none());
    }
}
