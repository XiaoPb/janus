//! Two protocol-specific drafts. No transport authority; device rows use cached discovery.
use super::*;
use janus_services::{
    SessionKey,
    ota::{self, OtaError, Package, Protocol},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Default)]
pub(super) struct Pages {
    smp: Draft,
    goodix: Draft,
}
impl Pages {
    fn get(&self, p: Protocol) -> &Draft {
        match p {
            Protocol::Smp => &self.smp,
            Protocol::GoodixNormal => &self.goodix,
        }
    }
    fn edit(&mut self, p: Protocol) -> &mut Draft {
        match p {
            Protocol::Smp => &mut self.smp,
            Protocol::GoodixNormal => &mut self.goodix,
        }
    }
    fn running(&self) -> bool {
        self.smp.running.is_some() || self.goodix.running.is_some()
    }
}

#[derive(Default)]
struct Draft {
    target: Option<SessionKey>,
    pending: bool,
    package: Option<Arc<Package>>,
    error: Option<OtaError>,
    running: Option<Arc<Run>>,
    finished: Option<Result<(), OtaError>>,
}
#[derive(Default)]
struct Run {
    cancel: AtomicBool,
    sent: AtomicUsize,
    total: AtomicUsize,
}
impl Draft {
    fn replace(&mut self, result: Result<Package, OtaError>) {
        self.finished = None;
        match result {
            Ok(pkg) => {
                self.package = Some(Arc::new(pkg));
                self.error = None;
            }
            Err(err) => {
                self.package = None;
                self.error = Some(err);
            }
        }
    }
    fn can_rehearse(&self, mock: bool, p: Protocol) -> bool {
        mock && !self.pending
            && self.running.is_none()
            && self
                .package
                .as_ref()
                .is_some_and(|pkg| pkg.info().protocol == p)
    }
    fn selected(&self, options: &[(SessionKey, String)]) -> Option<SessionKey> {
        self.target
            .filter(|k| options.iter().any(|(key, _)| key == k))
    }
}
fn choose(app: &mut JanusApp, p: Protocol, _window: &mut Window, cx: &mut Context<JanusApp>) {
    let draft = app.toolbox.ota.edit(p);
    if draft.pending || draft.running.is_some() {
        return;
    }
    #[cfg(windows)]
    let picker = {
        use crate::pages::file_picker::{Filter, pick};
        pick(
            _window,
            match p {
                Protocol::Smp => Filter::Smp,
                Protocol::GoodixNormal => Filter::Goodix,
            },
        )
    };
    #[cfg(not(windows))]
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    draft.pending = true;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                Some(path) => Some(
                    cx.background_spawn(async move { ota::inspect(p, &path) })
                        .await,
                ),
                None => None,
            },
            Ok(Ok(None)) => None,
            _ => Some(Err(OtaError::Io)),
        };
        let _ = this.update(cx, |app, cx| {
            let draft = app.toolbox.ota.edit(p);
            draft.pending = false;
            if let Some(r) = result {
                draft.replace(r);
            }
            cx.notify();
        });
    })
    .detach();
}
fn rehearse(app: &mut JanusApp, p: Protocol, cx: &mut Context<JanusApp>) {
    let mock = app.is_mock();
    if app.toolbox.ota.running() {
        return;
    }
    let draft = app.toolbox.ota.edit(p);
    if !draft.can_rehearse(mock, p) {
        return;
    }
    let Some(pkg) = draft.package.clone() else {
        return;
    };
    let run = Arc::new(Run::default());
    draft.running = Some(run.clone());
    draft.finished = None;
    let ticker = Arc::downgrade(&run);
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let keep = this.update(cx, |app, cx| {
                let same = app
                    .toolbox
                    .ota
                    .get(p)
                    .running
                    .as_ref()
                    .is_some_and(|live| ticker.ptr_eq(&Arc::downgrade(live)));
                if same && app.route == crate::Route::Tools {
                    cx.notify();
                }
                same
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        }
    })
    .detach();
    cx.notify();
    cx.spawn(async move |this, cx| {
        let worker = cx.background_spawn(async move {
            ota::simulate(&pkg, &run.cancel, |progress| {
                run.total.store(progress.total, Ordering::Relaxed);
                run.sent.store(progress.sent, Ordering::Relaxed);
            })
        });
        let result = worker.await;
        let _ = this.update(cx, |app, cx| {
            let draft = app.toolbox.ota.edit(p);
            draft.running = None;
            draft.finished = Some(result);
            cx.notify();
        });
    })
    .detach();
}
fn message(e: OtaError, en: bool) -> &'static str {
    let (zh, eng) = match e {
        OtaError::Io => ("固件读取失败", "Cannot read firmware"),
        OtaError::TooLarge => ("固件过大", "Firmware too large"),
        OtaError::InvalidPackage => ("固件包格式错误", "Invalid package"),
        OtaError::Ambiguous => ("存在多个可用镜像", "Multiple candidate images"),
        OtaError::InvalidImage => ("镜像无效", "Invalid image"),
        OtaError::Integrity => ("校验失败", "Integrity check failed"),
        OtaError::Cancelled => ("模拟已取消", "Simulation cancelled"),
        OtaError::Protocol => ("协议错误", "Protocol error"),
    };
    if en { eng } else { zh }
}
fn stack() -> Div {
    div().min_w_0().flex().flex_col().gap(px(space::MD))
}
fn row() -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::SM))
}
#[inline(never)]
pub(super) fn view(
    ctx: &PageContext<'_>,
    area: f32,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let en = ctx.language == janus_services::Language::English;
    let tr = |zh, eng| if en { eng } else { zh };
    let (p, format, mode) = match ctx.toolbox.active {
        Ota => (Protocol::Smp, "ZIP", "SMP / MCUmgr"),
        Goodix => (Protocol::GoodixNormal, "BIN / ZIP", "Goodix DFU · Normal"),
        _ => return div().into_any_element(),
    };
    let draft = ctx.toolbox.ota.get(p);
    let mut firmware = stack().child(
        row().justify_between().child(format).child(
            regular_button(Button::new("ota-file"))
                .label(tr("选择固件", "Choose firmware"))
                .primary()
                .disabled(draft.pending || draft.running.is_some())
                .on_click(cx.listener(move |app, _, w, cx| choose(app, p, w, cx))),
        ),
    );
    if draft.pending {
        firmware = firmware.child(tr("读取中", "Reading"));
    } else if let Some(error) = draft.error {
        firmware = firmware.child(div().text_color(rgb(t.warn)).child(message(error, en)));
    } else if let Some(pkg) = draft.package.as_ref() {
        let info = pkg.info();
        firmware = firmware
            .child(div().min_w_0().truncate().child(info.name.clone()))
            .child(kv_row(
                &t,
                tr("镜像大小", "Image size"),
                format!("{} B", info.size),
            ));
        for (label, value) in [
            (tr("目标板", "Board"), &info.target),
            (tr("固件版本", "Firmware version"), &info.version),
        ] {
            if let Some(s) = value {
                firmware = firmware.child(
                    row()
                        .justify_between()
                        .child(label)
                        .child(div().min_w_0().truncate().child(s.clone())),
                );
            }
        }
        let mut hash = stack().gap(px(space::XS)).child(
            div()
                .text_sm()
                .text_color(rgb(t.ink_muted))
                .child("SHA-256"),
        );
        for line in info.sha256.as_bytes().chunks(32) {
            hash = hash.child(
                div()
                    .text_sm()
                    .child(String::from_utf8_lossy(line).into_owned()),
            );
        }
        firmware = firmware.child(hash);
    }
    let mut target = stack().child(kv_row(&t, tr("协议", "Protocol"), mode));
    if ctx.mock() {
        if let Some(run) = draft.running.as_ref() {
            let sent = run.sent.load(Ordering::Relaxed);
            let total = run.total.load(Ordering::Relaxed);
            let fraction = (sent as f32 / total.max(1) as f32).min(1.);
            let cancel = run.clone();
            target = target
                .child(
                    row()
                        .justify_between()
                        .child(format!("{sent} / {total} B"))
                        .child(
                            regular_button(Button::new("ota-cancel"))
                                .label(tr("取消", "Cancel"))
                                .outline()
                                .disabled(run.cancel.load(Ordering::Relaxed))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cancel.cancel.store(true, Ordering::Relaxed);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    gpui_kit::component::progress::Progress::new("ota-progress")
                        .accessibility_label(tr("模拟升级", "Simulate upgrade"))
                        .value(fraction * 100.)
                        .color(rgb(t.accent)),
                );
        } else {
            target = target.child(
                row().child(
                    regular_button(Button::new("ota-simulate"))
                        .label(tr("模拟升级", "Simulate upgrade"))
                        .outline()
                        .disabled(ctx.toolbox.ota.running() || !draft.can_rehearse(ctx.mock(), p))
                        .on_click(cx.listener(move |app, _, _, cx| rehearse(app, p, cx))),
                ),
            );
            if let Some(result) = draft.finished {
                target = target.child(match result {
                    Ok(()) => tr("模拟完成", "Simulation complete"),
                    Err(e) => message(e, en),
                });
            }
        }
    } else {
        target = target.child(kv_row(
            &t,
            tr("升级", "Upgrade"),
            tr("仅离线检查", "Offline inspection only"),
        ));
        let mut devices = ctx.service.ota_devices(p);
        for (key, label) in &mut devices {
            let name = ctx.devices_ui.recording_name(*key);
            if !name.is_empty() {
                *label = format!("{name} · {label}");
            }
        }
        if !devices.is_empty() {
            let selected = draft.selected(&devices);
            target = target.child(crate::pages::choice::choice(
                if p == Protocol::Smp {
                    "ota-smp-device"
                } else {
                    "ota-goodix-device"
                },
                tr("设备", "Device"),
                selected,
                devices,
                move |app, key| app.toolbox.ota.edit(p).target = Some(key),
                cx,
            ));
        }
        target = target.child(
            row().child(
                regular_button(Button::new("ota-ble"))
                    .label(tr("扫描与连接", "Scan and connect"))
                    .outline()
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.goto(crate::Route::Ble);
                        app.select_tab(None);
                        cx.notify();
                    })),
            ),
        );
    }
    use crate::ui::grid::{Columns, Grid};
    let grid = Grid::new(area, Columns::Twelve);
    let split = grid.span(6)
        >= super::catalog::JOB_MIN_WIDTH
            + f32::from(ctx.service.settings().font_size().saturating_sub(14))
                * super::catalog::JOB_FONT_GROWTH;
    let mut columns = div()
        .flex()
        .items_start()
        .gap(px(grid.gutter()))
        .when(!split, |v| v.flex_col());
    for (title, content) in [
        (tr("固件", "Firmware"), firmware),
        (
            if ctx.mock() {
                tr("模拟升级", "Simulate upgrade")
            } else {
                tr("BLE 设备", "BLE devices")
            },
            target,
        ),
    ] {
        columns = columns.child(
            card(&t, Some(title.into()), content.into_any_element())
                .min_w_0()
                .when(split, |v| v.flex_1())
                .when(!split, |v| v.w_full()),
        );
    }
    columns.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Arc, OtaError, Pages, Protocol, SessionKey, message};
    #[test]
    fn drafts_do_not_cross_protocols_or_session_epochs() {
        let mut pages = Pages::default();
        let k = SessionKey {
            session_id: 271,
            epoch: 11,
        };
        let draft = pages.edit(Protocol::Smp);
        draft.target = Some(k);
        assert_eq!(draft.selected(&[(k, "Beacon".to_owned())]), Some(k));
        assert_eq!(
            draft.selected(&[(SessionKey { epoch: 12, ..k }, "Beacon".to_owned())]),
            None
        );
        draft.finished = Some(Ok(()));
        draft.replace(Err(OtaError::InvalidPackage));
        assert!(draft.finished.is_none());
        assert!(!draft.can_rehearse(true, Protocol::Smp));
        let other = pages.get(Protocol::GoodixNormal);
        assert!(other.target.is_none() && other.error.is_none());
    }
    #[test]
    fn rehearsal_lock_is_shared_and_errors_are_localized() {
        let mut pages = Pages::default();
        assert!(!pages.running());
        pages.edit(Protocol::GoodixNormal).running = Some(Arc::default());
        assert!(pages.running());
        for err in [
            OtaError::Io,
            OtaError::TooLarge,
            OtaError::InvalidPackage,
            OtaError::Ambiguous,
            OtaError::InvalidImage,
            OtaError::Integrity,
            OtaError::Cancelled,
            OtaError::Protocol,
        ] {
            assert_ne!(message(err, true), message(err, false));
        }
    }

    #[test]
    fn inspected_goodix_snapshot_is_rehearsable_only_in_mock() {
        use std::{fs, sync::atomic::AtomicBool};
        let dir = std::env::temp_dir().join(format!("janus-ui-ota-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("wearable.bin");
        let mut data = vec![0; 2048 + 48];
        data[2048..2050].copy_from_slice(b"DG");
        data[2050..2052].copy_from_slice(&19u16.to_le_bytes());
        data[2052..2056].copy_from_slice(&2048u32.to_le_bytes());
        data[2060..2064].copy_from_slice(&0x10000u32.to_le_bytes());
        fs::write(&path, &data).unwrap();
        let mut pages = Pages::default();
        let protocol = Protocol::GoodixNormal;
        let draft = pages.edit(protocol);
        draft.replace(super::ota::inspect(protocol, &path));
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
        assert!(draft.can_rehearse(true, protocol));
        assert!(!draft.can_rehearse(false, protocol));
        assert!(!draft.can_rehearse(true, Protocol::Smp));
        let mut sent = 0;
        super::ota::simulate(
            draft.package.as_ref().unwrap(),
            &AtomicBool::new(false),
            |event| {
                sent = event.sent;
            },
        )
        .unwrap();
        assert_eq!(sent, data.len());
    }
}
