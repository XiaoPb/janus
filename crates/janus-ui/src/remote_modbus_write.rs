//! Only the local, active primary window can approve an exact remote Modbus write.
use crate::ui::NeutralOutline as _;
use crate::{
    JanusApp,
    pages::protocols::modbus::write_value_lines,
    ui::{Tokens, design::space, regular_button},
};
use gpui_kit::{
    component::{
        Disableable as _, WindowExt as _,
        button::{Button, ButtonVariants as _},
    },
    *,
};
use janus_services::{Language, ModbusMode, ModbusWritePreview};

pub(super) fn banner(
    app: &JanusApp,
    t: Tokens,
    window: &Window,
    cx: &mut Context<JanusApp>,
) -> Option<Stateful<Div>> {
    let pending = app.service.modbus_remote_pending_writes();
    let preview = pending.first()?.clone();
    let count = pending.len();
    let en = app.language == Language::English;
    let origin = window.window_handle();
    let id = preview.id;
    Some(
        div()
            .id("modbus-remote-approval-banner")
            .w_full()
            .flex()
            .items_center()
            .gap(px(space::SM))
            .px(px(space::MD))
            .py(px(space::XS))
            .bg(crate::theme::glass::fill(
                t,
                t.surface_hover,
                crate::theme::glass::Layer::Preview,
            ))
            .child(div().flex_1().min_w_0().child(if en {
                format!("Modbus writes awaiting your approval: {count}")
            } else {
                format!("等待你确认的 Modbus 写入：{count}")
            }))
            .child(
                regular_button(Button::new("remote-modbus-review"))
                    .neutral_outline()
                    .label(if en { "Review" } else { "查看" })
                    .disabled(app.shell_locked() || app.searching)
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if w.window_handle() != origin
                            || !w.is_window_active()
                            || app.shell_locked()
                            || app.searching
                        {
                            return;
                        }
                        // Never redirect a click intended for an old request to a new one.
                        if let Some(p) = app
                            .service
                            .modbus_remote_pending_writes()
                            .into_iter()
                            .find(|p| p.id == id)
                        {
                            review(p, en, t, w, cx);
                        }
                    })),
            ),
    )
}

fn review(
    p: ModbusWritePreview,
    en: bool,
    t: Tokens,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let id = p.id;
    let key = p.key;
    let origin = window.window_handle();
    let owner = cx.weak_entity();
    let reject = owner.clone();
    let lines = write_value_lines(&p.request);
    let scroll = ScrollHandle::new();
    let detail = if en {
        format!(
            "Target: {} · {} · Unit {} · FC{} · Address {} · Quantity {} · Timeout {} ms",
            p.label,
            if p.mode == ModbusMode::Tcp {
                "TCP"
            } else {
                "RTU"
            },
            p.request.unit,
            p.request.function(),
            p.request.address,
            p.request.quantity(),
            p.timeout_ms
        )
    } else {
        format!(
            "目标：{} · {} · 站号 {} · FC{} · 地址 {} · 数量 {} · 超时 {} ms",
            p.label,
            if p.mode == ModbusMode::Tcp {
                "TCP"
            } else {
                "RTU"
            },
            p.request.unit,
            p.request.function(),
            p.request.address,
            p.request.quantity(),
            p.timeout_ms
        )
    };
    // Controlled origin is set by the trusted host, not the agent or script.
    let source = match p.origin {
        Some(janus_services::RemoteModbusWriteOrigin::Mcp) => "MCP",
        Some(janus_services::RemoteModbusWriteOrigin::Lua) => "Lua",
        None => return, // Manual previews are never accepted by this dialog.
    };
    let requester = if en {
        format!("Source: {source} · Session {}", key.session_id)
    } else {
        format!("来源：{source} · 会话 {}", key.session_id)
    };
    let echo_risk = p.mode == ModbusMode::Rtu && matches!(p.request.function(), 5 | 6);
    window.open_dialog(cx, move |dialog, window, _| {
        let owner = owner.clone();
        let reject = reject.clone();
        let confirm_owner = owner.clone();
        let reject_owner = reject.clone();
        let detail = detail.clone();
        let requester = requester.clone();
        let lines = lines.clone();
        let scroll = scroll.clone();
        dialog
            .title(if en { "Approve one Modbus write" } else { "确认一次 Modbus 写入" })
            .width(px(620.).min(window.viewport_size().width - px(space::PAGE)))
            .overlay_closable(false)
            .close_button(false)
            .on_cancel(move |_, w, cx| {
                if w.window_handle() == origin && w.is_window_active() {
                    let _ = reject.update(cx, |app, cx| { if app.service.modbus_reject_remote_write(id) {
                            crate::runtime_log::modbus_approval(id, key, crate::runtime_log::ModbusApproval::Rejected);
                        }
                        cx.notify(); });
                }
                true
            })
            .content(move |content, window, _| {
                let mut details = div().flex().flex_col().gap(px(space::SM))
                    .child(requester.clone())
                    .child(detail.clone())
                    .child(div().text_color(rgb(t.warn)).child(if en {
                        "This operation changes the target. Nothing has been sent. Confirmation cannot undo a queued write."
                    } else {
                        "本操作将修改目标；尚未发送。确认后已入队的写入无法撤回。"
                    }));
                if echo_risk {
                    details = details.child(if en {
                        "RTU FC5/6 replies can match local echo; a reply does not independently prove device state."
                    } else {
                        "RTU FC5/6 的回复可能与本地回显相同；回复不能独立证明设备状态。"
                    });
                }
                content.child(details.child(div().id("remote-modbus-values")
                    .track_scroll(&scroll).overflow_y_scroll()
                    .h(window.viewport_size().height * 0.32)
                    .children(lines.iter().cloned().map(|line| div().py(px(space::XS)).child(line)))))
            })
            .footer(div().flex().flex_wrap().justify_end().gap(px(space::SM))
                .child(regular_button(Button::new("remote-modbus-reject")).neutral_outline()
                    .label(if en {"Reject"} else {"拒绝"})
                    .on_click(move |_, w, cx| {
                        if w.window_handle() != origin || !w.is_window_active() { return; }
                        let _ = reject_owner.update(cx, |app,cx| { if app.service.modbus_reject_remote_write(id) {
                            crate::runtime_log::modbus_approval(id, key, crate::runtime_log::ModbusApproval::Rejected);
                        }
                        cx.notify(); });
                        w.close_dialog(cx);
                    }))
                .child(regular_button(Button::new("remote-modbus-confirm")).danger()
                    .label(if en {"Confirm and send once"} else {"确认并发送一次"})
                    .on_click(move |_, w, cx| {
                        if w.window_handle() != origin || !w.is_window_active() { return; }
                        let submitted = confirm_owner.update(cx, |app,cx| {
                            let outcome = match app.service.modbus_confirm_remote_write(id) {
                                Ok(request) => crate::runtime_log::ModbusApproval::Submitted(request),
                                Err(_) => crate::runtime_log::ModbusApproval::NotSubmitted,
                            };
                            crate::runtime_log::modbus_approval(id, key, outcome);
                            cx.notify();
                            matches!(outcome, crate::runtime_log::ModbusApproval::Submitted(_))
                        }).unwrap_or(false);
                        w.close_dialog(cx);
                        // Report local admission, not a claim that the target applied a write.
                        use crate::operation_notice::{Notice,NoticeKind,show};
                        let message = match (submitted,en) {
                            (true,true) => "Modbus write queued; response pending.",
                            (true,false) => "Modbus 写入已入队，等待回复。",
                            (false,true) => "Modbus write not submitted. Review a fresh request.",
                            (false,false) => "Modbus 写入未提交，请核对新请求。",
                        };
                        show(Notice::new(if submitted{NoticeKind::Info}else{NoticeKind::Error},"Modbus",message).language(en), t,w,cx);
                    })))
    });
}

/// Actual GPUI button hit-testing and dialog on top of a software-only local TCP peer.
#[cfg(all(test, feature = "fixture-driver"))]
#[::core::prelude::v1::test]
fn remote_modbus_review_click_only_submits_after_explicit_confirm() {
    std::thread::Builder::new()
        .name("remote-modbus-ui".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            gpui_kit::run_test(
                1,
                &[],
                0,
                &mut |dispatcher, _| {
                    let mut cx = gpui_kit::TestAppContext::build(
                        dispatcher.clone(),
                        Some("remote-modbus-review"),
                    );
                    let _refs = cx.app.borrow().ref_counts_drop_handle();
                    approval_fixture(&mut cx);
                    cx.run_until_parked();
                    cx.update(|cx| {
                        cx.background_executor().forbid_parking();
                        cx.quit();
                    });
                    cx.run_until_parked();
                    drop(cx);
                    dispatcher.drain_tasks();
                },
                None,
            )
        })
        .unwrap()
        .join()
        .unwrap();
}

#[cfg(all(test, feature = "fixture-driver"))]
fn approval_fixture(cx: &mut TestAppContext) {
    use gpui_kit::{base::Root, test::TestWindowExt as _};
    use janus_services::{
        AppService, LuaConnections, LuaProfile, ModbusWriteRequest, ModbusWriteValues,
        NetworkTarget, ServiceMode,
    };
    use std::{
        io::Read,
        net::TcpListener,
        sync::{Arc, atomic::AtomicBool},
        time::{Duration, Instant},
    };
    struct Probe(Entity<JanusApp>);
    impl Render for Probe {
        fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let el = self.0.update(cx, |app, cx| {
                banner(
                    app,
                    Tokens::for_theme(janus_services::ThemeMode::Light),
                    w,
                    cx,
                )
            });
            div().size_full().flex().flex_col().children(el)
        }
    }
    cx.update(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(true);
    });
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut owner = None;
    let handle = cx.open_window(size(px(800.), px(600.)), |w, cx: &mut Context<Root>| {
        let app = cx.new(|cx| {
            JanusApp::new(
                w,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        });
        owner = Some(app.clone());
        let probe = cx.new(|_| Probe(app));
        Root::new(probe, w, cx)
    });
    let owner = owner.unwrap();
    // GPUI test windows are not focused initially. Exercise the same active-window
    // check as the production UI, rather than bypassing it in the fixture.
    cx.update_window(handle.into(), |_, w, _| w.activate_window())
        .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, w, _| assert!(w.is_window_active()))
        .unwrap();
    // Start the isolated lease only after the GPUI test window is ready and active.
    let mut lease = LuaConnections::new(
        vec![(
            "test".into(),
            LuaProfile::modbus_write_tcp(NetworkTarget::Tcp(listener.local_addr().unwrap()))
                .unwrap(),
        )],
        Arc::new(AtomicBool::new(false)),
        Instant::now() + Duration::from_secs(60),
    )
    .unwrap();
    let req = ModbusWriteRequest {
        unit: 1,
        address: 2,
        values: ModbusWriteValues::SingleRegister(4660),
    };
    let update = |cx: &mut TestAppContext,
                  f: &mut dyn FnMut(&mut JanusApp, &mut Context<JanusApp>)| {
        cx.update_window(handle.into(), |_, _, cx| {
            owner.update(cx, |app, cx| f(app, cx))
        })
        .unwrap();
    };
    update(cx, &mut |app, _| {
        app.service = AppService::new();
        app.events = app.service.subscribe(janus_services::EventFilter::all());
        lease.begin(&app.service, "test").unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut key = None;
    while key.is_none() {
        update(cx, &mut |app, _| {
            key = lease.poll(&mut app.service, "test").unwrap();
        });
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_nonblocking(true).unwrap();
    let mut ticket = 0;
    update(cx, &mut |app, cx| {
        ticket = lease
            .modbus_prepare_write_guarded(&mut app.service, "test", req.clone(), 1000, || true)
            .unwrap()
            .id;
        cx.notify();
    });
    let click = |cx: &mut TestAppContext, target: &'static str| {
        cx.update_window(handle.into(), |_, w, cx| {
            w.render_frame(cx);
            assert!(w.find(target).visible());
            w.click(target, cx);
        })
        .unwrap();
    };
    let mut extra = [0u8; 1];
    assert_eq!(
        peer.read(&mut extra).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    click(cx, "remote-modbus-review");
    assert_eq!(
        peer.read(&mut extra).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    click(cx, "remote-modbus-reject");
    update(cx, &mut |app, cx| {
        assert!(app.service.modbus_remote_pending_writes().is_empty());
        assert!(app.service.modbus_confirm_remote_write(ticket).is_err());
        ticket = lease
            .modbus_prepare_write_guarded(&mut app.service, "test", req.clone(), 1000, || true)
            .unwrap()
            .id;
        cx.notify();
    });
    click(cx, "remote-modbus-review");
    click(cx, "remote-modbus-confirm");
    peer.set_nonblocking(false).unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut wire = [0u8; 12];
    peer.read_exact(&mut wire).unwrap();
    assert_eq!(&wire[2..], &[0, 0, 0, 6, 1, 6, 0, 2, 0x12, 0x34]);
    update(cx, &mut |app, _| {
        assert!(app.service.modbus_confirm_remote_write(ticket).is_err());
        lease.shutdown(&mut app.service);
    });
}
