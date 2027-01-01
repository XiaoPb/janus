use super::*;
use gpui_kit::{App, RenderOnce, WeakEntity, component::input::InputState};
use janus_services::acquisition::{Action, Definition, JobKey, Scheduler, Source, State};
use std::time::Instant;

#[derive(Default)]
pub(super) struct Polling {
    engine: Scheduler,
    open: bool,
    draft_slot: Option<u32>,
    draft_mode: u8,
    draft_path: Option<(String, String)>,
    invalid: bool,
    edit: Option<Definition>,
    edit_revision: u64,
}
impl Polling {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.engine.deadline()
    }
    pub(super) fn stop_owner(&mut self, owner: u64) {
        self.engine.stop_owner(owner);
    }
    pub(super) fn retire_owner(&mut self, owner: u64) {
        self.engine.retire_owner(owner);
    }
    pub(super) fn stop_changed(&mut self, owner: u64, before: &Board, current: &Board) {
        for def in &before.acquisitions {
            if !current.acquisitions.contains(def) {
                self.engine.stop_for(JobKey {
                    owner,
                    definition: def.id,
                });
            }
        }
    }
    pub(super) fn release_board(&mut self) {
        self.edit = None;
        self.draft_slot = None;
        self.draft_path = None;
        self.invalid = false;
        self.edit_revision = self.edit_revision.wrapping_add(1);
    }
    pub(crate) fn observe(
        &mut self,
        key: janus_services::SessionKey,
        event: &janus_services::TransportEvent,
        now: Instant,
    ) -> bool {
        self.engine.observe(key, event, now)
    }
}
fn source(w: &Workspace, def: &Definition) -> Option<Source> {
    let live = w.hub.slots.get(&def.slot)?;
    (!live.invalid && !live.disconnected).then_some(Source {
        session: live.target.session,
        binding: live.target.binding,
    })
}
impl Workspace {
    pub(crate) fn acquisition_deadline(&self) -> Option<Instant> {
        self.polling.deadline()
    }
    pub(crate) fn tick_acquisition(
        &mut self,
        s: &mut janus_services::AppService,
        now: Instant,
    ) -> bool {
        let active: std::collections::HashSet<_> = self.polling.engine.active_keys().collect();
        let mut current = HashMap::new();
        for (owner, board_id) in self.tabs.open_boards() {
            let Some(board) = self.board_by_id(board_id) else {
                continue;
            };
            for d in &board.acquisitions {
                let key = JobKey {
                    owner,
                    definition: d.id,
                };
                if !active.contains(&key) {
                    continue;
                }
                let src = if board_id == self.doc.board_id {
                    if self.recording.is_some() || self.paused {
                        None
                    } else {
                        source(self, d).filter(|src| {
                            self.hub.slots.get(&d.slot).is_some_and(|live| {
                                sources::Target::read(s, src.binding).as_ref() == Some(&live.target)
                            })
                        })
                    }
                } else {
                    self.parked
                        .get(&board_id)
                        .and_then(|slots| slots.get(&d.slot))
                        .and_then(|p| {
                            p.acquisition_source(
                                s,
                                board.slots.iter().find(|slot| slot.id == d.slot)?,
                            )
                        })
                };
                if let Some(src) = src {
                    current.insert(key, (d.clone(), src));
                }
            }
        }
        self.polling.engine.tick_owned(s, now, |key, d, src| {
            current.get(&key).is_some_and(|(c, b)| c == d && *b == src)
        })
    }
    fn acquisition_key(&self, id: u32) -> Option<JobKey> {
        Some(JobKey {
            owner: self.tabs.id(self.doc.board_id)?,
            definition: id,
        })
    }
    fn acquisition_state(&self, id: u32) -> Option<State> {
        self.polling.engine.state_for(self.acquisition_key(id)?)
    }
    fn acquisition_failure(&self, id: u32) -> Option<&str> {
        self.polling.engine.failure_for(self.acquisition_key(id)?)
    }
    pub(super) fn stop_acquisition_slot(&mut self, slot: u32) {
        let ids: Vec<_> = self
            .doc
            .acquisitions
            .iter()
            .filter(|d| d.slot == slot)
            .map(|d| d.id)
            .collect();
        for id in ids {
            self.stop_acquisition_rule(id);
        }
    }
    fn stop_acquisition_rule(&mut self, id: u32) {
        if let Some(key) = self.acquisition_key(id) {
            self.polling.engine.stop_for(key);
        }
    }
    fn start_acquisition_rule(&mut self, def: Definition, src: Source, now: Instant) -> bool {
        self.acquisition_key(def.id)
            .is_some_and(|key| self.polling.engine.start_for(key, def, src, now))
    }
    pub(crate) fn observe_acquisition(
        &mut self,
        key: janus_services::SessionKey,
        event: &janus_services::TransportEvent,
        now: Instant,
    ) -> bool {
        self.polling.observe(key, event, now)
    }
    pub(crate) fn stop_acquisition(&mut self) {
        if let Some(owner) = self.tabs.id(self.doc.board_id) {
            self.polling.stop_owner(owner);
        }
    }
}
fn parse(mode: u8, arg: &str, path: Option<(String, String)>) -> Option<Action> {
    let args: Vec<_> = arg.split_whitespace().collect();
    match mode {
        0 => Some(Action::RawText {
            payload: arg.to_owned(),
        }),
        1 => Some(Action::RawHex {
            payload: arg.to_owned(),
        }),
        2 => path.map(|(service, characteristic)| Action::BleRead {
            service,
            characteristic,
        }),
        3 => Some(Action::RpcVersion {
            kind: arg.trim().parse().ok()?,
        }),
        4 => Some(Action::RpcRegister {
            address: args.first()?.parse().ok()?,
            count: args.get(1)?.parse().ok()?,
        })
        .filter(|_| args.len() == 2),
        5 => Some(Action::RpcLink {
            kind: arg.trim().parse().ok()?,
        }),
        6 => Some(Action::Gh3220Link),
        7 => Some(Action::Gh3220Register {
            address: args.first()?.parse().ok()?,
            count: args.get(1)?.parse().ok()?,
        })
        .filter(|_| args.len() == 2),
        8 => Some(Action::ModbusRead {
            unit: args.first()?.parse().ok()?,
            function: args.get(1)?.parse().ok()?,
            address: args.get(2)?.parse().ok()?,
            quantity: args.get(3)?.parse().ok()?,
            timeout_ms: args.get(4)?.parse().ok()?,
        })
        .filter(|_| args.len() == 5),
        9 => Some(Action::Gh3220Version {
            kind: arg.trim().parse().ok()?,
        }),
        10 => Some(Action::Gh3220Opened),
        _ => None,
    }
}
fn mode_labels(en: bool) -> Vec<(u8, String)> {
    [
        (0, word(en, "文本发送", "Text TX")),
        (1, word(en, "HEX 发送", "HEX TX")),
        (2, "BLE GATT Read"),
        (3, "RPC Version"),
        (4, "RPC Reg Read"),
        (5, "RPC Link Status"),
        (6, "GH3220 Link Check"),
        (7, "GH3220 Reg Read"),
        (8, "Modbus FC01–04"),
        (9, "GH3220 Version"),
        (10, "GH3220 Opened Functions"),
        (11, "MQTT UTF-8"),
        (12, "MQTT HEX"),
    ]
    .into_iter()
    .map(|(m, s)| (m, s.into()))
    .collect()
}
fn mode_of(a: &Action) -> u8 {
    match a {
        Action::RawText { .. } => 0,
        Action::RawHex { .. } => 1,
        Action::MqttPublish { hex, .. } => {
            if *hex {
                12
            } else {
                11
            }
        }
        Action::BleRead { .. } => 2,
        Action::RpcVersion { .. } => 3,
        Action::RpcRegister { .. } => 4,
        Action::RpcLink { .. } => 5,
        Action::Gh3220Link => 6,
        Action::Gh3220Version { .. } => 9,
        Action::Gh3220Opened => 10,
        Action::Gh3220Register { .. } => 7,
        Action::ModbusRead { .. } => 8,
    }
}
fn arguments(a: &Action) -> String {
    match a {
        Action::RawText { payload }
        | Action::RawHex { payload }
        | Action::MqttPublish { payload, .. } => payload.clone(),
        Action::RpcVersion { kind } | Action::RpcLink { kind } | Action::Gh3220Version { kind } => {
            kind.to_string()
        }
        Action::RpcRegister { address, count } | Action::Gh3220Register { address, count } => {
            format!("{address} {count}")
        }
        Action::ModbusRead {
            unit,
            function,
            address,
            quantity,
            timeout_ms,
        } => format!("{unit} {function} {address} {quantity} {timeout_ms}"),
        _ => String::new(),
    }
}
fn description(a: &Action) -> String {
    match a {
        Action::RawText { payload } | Action::RawHex { payload } => {
            format!("{} chars", payload.len())
        }
        Action::MqttPublish {
            topic,
            qos,
            payload,
            ..
        } => format!("{topic} · QoS {qos} · {} chars", payload.len()),
        Action::BleRead {
            service,
            characteristic,
        } => format!("{service}/{characteristic}"),
        _ => arguments(a),
    }
}
pub(super) fn toolbar(app: &JanusApp, cx: &mut Context<JanusApp>) -> Div {
    let w = &app.dashboard;
    let en = app.language == Language::English;
    let tr = |z, e| word(en, z, e);
    let mut out = stack().flex_none().child(
        row()
            .child(
                ui::regular_button(Button::new("board-polling-toggle"))
                    .label(tr("主动采集", "Active acquisition"))
                    .on_click(cx.listener(|a, _, _, cx| {
                        a.dashboard.polling.open = !a.dashboard.polling.open;
                        cx.notify()
                    })),
            )
            .when(!w.doc.acquisitions.is_empty(), |r| {
                r.child(
                    ui::regular_button(Button::new("board-polling-stop"))
                        .label(tr("全部停止", "Stop all"))
                        .on_click(cx.listener(|a, _, _, cx| {
                            a.dashboard.stop_acquisition();
                            cx.notify()
                        })),
                )
            }),
    );
    if !w.polling.open {
        return out;
    }
    let mut list = stack()
        .id("board-polling-list")
        .max_h(px(160.))
        .overflow_y_scroll();
    for d in &w.doc.acquisitions {
        let id = d.id;
        let status = w.acquisition_state(id).unwrap_or(State::Stopped);
        let running = matches!(status, State::Waiting | State::Pending);
        let name = w
            .doc
            .slots
            .iter()
            .find(|s| s.id == d.slot)
            .map(|s| s.label.clone())
            .unwrap_or_default();
        let action = mode_labels(en)
            .into_iter()
            .find(|x| x.0 == mode_of(&d.action))
            .unwrap()
            .1;
        let status_text = match status {
            State::Waiting => tr("运行中", "Running"),
            State::Pending => tr("等待响应", "Pending"),
            State::Stopped => tr("已停止", "Stopped"),
            State::Failed => tr("失败", "Failed"),
        };
        let owner = w.tabs.id(w.doc.board_id);
        let def = d.clone();
        let edit_def = d.clone();
        let tooltip = w.acquisition_failure(id).unwrap_or("").to_string();
        list = list.child(
            row()
                .child(div().flex_1().min_w_0().child(format!(
                    "{name} · {action} · {} ms · {status_text}",
                    d.interval_ms
                )))
                .child(
                    ui::regular_button(Button::new(format!("board-polling-run-{id}")))
                        .label(if running {
                            tr("停止", "Stop")
                        } else {
                            tr("启动", "Start")
                        })
                        .when(!tooltip.is_empty(), |b| b.tooltip(tooltip.clone()))
                        .disabled(
                            !running
                                && (source(w, d).is_none() || w.recording.is_some() || w.paused),
                        )
                        .on_click(cx.listener(move |a, _, _, cx| {
                            let w = &mut a.dashboard;
                            if w.tabs.id(w.doc.board_id) != owner {
                                return;
                            }
                            if running {
                                w.stop_acquisition_rule(id);
                            } else if w.recording.is_none()
                                && !w.paused
                                && w.doc.acquisitions.contains(&def)
                            {
                                if let Some(src) = source(w, &def) {
                                    w.polling.invalid =
                                        !w.start_acquisition_rule(def.clone(), src, Instant::now());
                                }
                            }
                            let _ = a.event_continue.try_send(());
                            cx.notify();
                        })),
                )
                .child(
                    ui::regular_button(Button::new(format!("board-polling-edit-{id}")))
                        .label(tr("编辑", "Edit"))
                        .tooltip(description(&d.action))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            if a.dashboard.tabs.id(a.dashboard.doc.board_id) != owner {
                                return;
                            }
                            let p = &mut a.dashboard.polling;
                            p.draft_slot = Some(edit_def.slot);
                            p.draft_mode = mode_of(&edit_def.action);
                            p.draft_path = match &edit_def.action {
                                Action::BleRead {
                                    service,
                                    characteristic,
                                } => Some((service.clone(), characteristic.clone())),
                                _ => None,
                            };
                            p.edit = Some(edit_def.clone());
                            p.edit_revision = p.edit_revision.wrapping_add(1);
                            cx.notify();
                        })),
                )
                .child(
                    ui::regular_button(Button::new(format!("board-polling-remove-{id}")))
                        .label(tr("删除", "Remove"))
                        .on_click(cx.listener(move |a, _, _, cx| {
                            let w = &mut a.dashboard;
                            if w.tabs.id(w.doc.board_id) != owner {
                                return;
                            }
                            let mut doc = w.doc.clone();
                            doc.acquisitions.retain(|d| d.id != id);
                            if w.commit(doc) {
                                w.stop_acquisition_rule(id);
                                if w.polling.edit.as_ref().is_some_and(|d| d.id == id) {
                                    w.polling.edit = None;
                                    w.polling.edit_revision =
                                        w.polling.edit_revision.wrapping_add(1);
                                }
                            }
                            cx.notify()
                        })),
                ),
        );
    }
    out = out.child(list);
    let slots = w
        .doc
        .slots
        .iter()
        .map(|s| (s.id, s.label.clone()))
        .collect();
    let selected = w
        .polling
        .draft_slot
        .filter(|id| w.doc.slots.iter().any(|s| s.id == *id))
        .or_else(|| w.doc.slots.first().map(|s| s.id));
    let protocol = selected
        .and_then(|id| w.doc.slots.iter().find(|s| s.id == id))
        .map(|s| s.protocol.as_str())
        .unwrap_or_default();
    let mqtt = selected
        .and_then(|id| w.hub.slots.get(&id))
        .is_some_and(|l| l.target.binding.transport == janus_services::TransportType::Mqtt)
        || w.polling.edit.as_ref().is_some_and(|d| {
            Some(d.slot) == selected && matches!(d.action, Action::MqttPublish { .. })
        });
    let available = mode_labels(en)
        .into_iter()
        .filter(|(mode, _)| {
            if mqtt {
                matches!(mode, 11 | 12)
            } else {
                match protocol {
                    "ble-gatt" => *mode == 2,
                    "modbus-read" => *mode == 8,
                    "gh-rpc" => matches!(mode, 0 | 1 | 3 | 4 | 5),
                    "gh-uprotocol" => matches!(mode, 0 | 1 | 6 | 7 | 9 | 10),
                    "" => false,
                    _ => matches!(mode, 0 | 1),
                }
            }
        })
        .collect::<Vec<_>>();
    let mode = available
        .iter()
        .find(|(m, _)| *m == w.polling.draft_mode)
        .or_else(|| available.first())
        .map(|x| x.0)
        .unwrap_or(0);
    out = out.child(
        row()
            .child(div().flex_1().min_w_0().child(super::super::choice::select(
                "board-poll-source",
                tr("数据源", "Source"),
                tr("选择数据源", "Select source"),
                selected,
                slots,
                |a, id, _, cx| {
                    a.dashboard.polling.draft_slot = Some(id);
                    a.dashboard.polling.draft_path = None;
                    cx.notify()
                },
                cx,
            )))
            .child(div().flex_1().min_w_0().child(super::super::choice::select(
                "board-poll-mode",
                tr("请求类型", "Request"),
                tr("选择类型", "Choose type"),
                Some(mode),
                available,
                |a, m, _, cx| {
                    a.dashboard.polling.draft_mode = m;
                    a.dashboard.polling.draft_path = None;
                    cx.notify()
                },
                cx,
            ))),
    );
    if mode == 2 {
        let paths = selected
            .and_then(|id| w.hub.slots.get(&id))
            .filter(|l| !l.invalid && !l.disconnected && l.target.binding.protocol.id == "ble-gatt")
            .map(|l| app.service.standard_gatt_readable_paths(l.target.session))
            .unwrap_or_default();
        let options = paths
            .into_iter()
            .map(|p| {
                let k = (
                    format!("{:032x}", p.service),
                    format!("{:032x}", p.characteristic),
                );
                let label =
                    janus_services::ble_gatt::characteristic_info(p.service, p.characteristic)
                        .map(|info| {
                            format!(
                                "{} / {} ({:04X})",
                                info.service_name, info.characteristic_name, info.characteristic
                            )
                        })
                        .unwrap_or_else(|| k.1.clone());
                (k, label)
            })
            .collect();
        out = out.child(super::super::choice::select(
            "board-poll-path",
            tr("可读取特征", "Readable characteristic"),
            tr("选择特征", "Select characteristic"),
            w.polling.draft_path.clone(),
            options,
            |a, p, _, cx| {
                a.dashboard.polling.draft_path = Some(p);
                cx.notify()
            },
            cx,
        ));
    }
    out.child(tr("请求保存到布局；仅显式启动才会发送。切换标签或页面不停止采集，文本/HEX 只确认发送完成，请勿填写敏感凭据。","Requests are saved with the layout and run only when explicitly started. Acquisition continues when switching tabs or pages. Text/HEX confirms sending, not replies; do not enter credentials.")).child(Inputs {
        view: cx.entity().downgrade(),
        owner: w.doc.board_id,
        slot: selected,
        mode,
        edit:w.polling.edit.clone(),
        revision:w.polling.edit_revision,
    })
    .when(w.polling.edit.is_some(),|d|d.child(ui::regular_button(Button::new("board-poll-cancel-edit")).label(tr("取消编辑","Cancel edit")).on_click(cx.listener(|a,_,_,cx|{a.dashboard.polling.edit=None;a.dashboard.polling.edit_revision=a.dashboard.polling.edit_revision.wrapping_add(1);cx.notify()}))))
    .when(w.polling.invalid, |d| {
        d.child(tr(
            "配置无效、重复或有未完成请求。",
            "Invalid or duplicate action, or an earlier request is pending.",
        ))
    })
}
#[derive(IntoElement)]
struct Inputs {
    view: WeakEntity<JanusApp>,
    owner: Uuid,
    slot: Option<u32>,
    mode: u8,
    edit: Option<Definition>,
    revision: u64,
}
impl RenderOnce for Inputs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let en = self
            .view
            .read_with(cx, |a, _| a.language == Language::English)
            .unwrap_or(false);
        let tr = |z, e| word(en, z, e);
        let hint = match self.mode {
            0 | 11 => tr("UTF-8 内容（原样发送）", "UTF-8 payload (verbatim)"),
            1 | 12 => "HEX: 01 02 03",
            3 | 5 | 9 => tr("类型编号 (十进制)", "Kind (decimal)"),
            4 | 7 => tr("地址 数量 (十进制)", "Address count (decimal)"),
            8 => tr(
                "站号 功能码 地址 数量 超时ms",
                "Unit FC address quantity timeout-ms",
            ),
            _ => "",
        };
        let interval_default = self
            .edit
            .as_ref()
            .map(|d| d.interval_ms.to_string())
            .unwrap_or_else(|| "1000".into());
        let interval = window.use_keyed_state(
            format!("poll-interval-{}-{}", self.owner, self.revision),
            cx,
            |w, c| InputState::new(w, c).default_value(interval_default),
        );
        let arg = window.use_keyed_state(
            format!("poll-arg-{}-{}-{}", self.owner, self.mode, self.revision),
            cx,
            |w, c| {
                let default = self
                    .edit
                    .as_ref()
                    .filter(|d| mode_of(&d.action) == self.mode)
                    .map(|d| arguments(&d.action));
                InputState::new(w, c).default_value(default.unwrap_or_else(|| {
                    match self.mode {
                        3 | 9 => "1",
                        5 => "0",
                        4 | 7 => "0 1",
                        8 => "1 3 0 1 1000",
                        _ => "",
                    }
                    .into()
                }))
            },
        );
        let topic = window.use_keyed_state(
            format!("poll-topic-{}-{}", self.owner, self.revision),
            cx,
            |w, c| {
                InputState::new(w, c).default_value(
                    self.edit
                        .as_ref()
                        .and_then(|d| match &d.action {
                            Action::MqttPublish { topic, .. } => Some(topic.clone()),
                            _ => None,
                        })
                        .unwrap_or_default(),
                )
            },
        );
        let qos = window.use_keyed_state(
            format!("poll-qos-{}-{}", self.owner, self.revision),
            cx,
            |w, c| {
                InputState::new(w, c).default_value(
                    self.edit
                        .as_ref()
                        .and_then(|d| match &d.action {
                            Action::MqttPublish { qos, .. } => Some(qos.to_string()),
                            _ => None,
                        })
                        .unwrap_or_else(|| "0".into()),
                )
            },
        );
        let slot = self.slot;
        let owner = self.owner;
        let mode = self.mode;
        let view = self.view;
        let show_arg = !matches!(mode, 2 | 6 | 10);
        let edit_id = self.edit.as_ref().map(|d| d.id);
        stack()
            .when(matches!(mode, 11 | 12), |d| {
                d.child(
                    row()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(tr("发布主题", "Publish topic"))
                                .child(ui::regular_input(&topic)),
                        )
                        .child(
                            div()
                                .w(px(96.))
                                .child("QoS (0/1/2)")
                                .child(ui::regular_input(&qos)),
                        ),
                )
            })
            .child(
                row()
                    .child(
                        div()
                            .w(px(132.))
                            .child(tr("周期 (ms)", "Interval (ms)"))
                            .child(ui::regular_input(&interval)),
                    )
                    .when(show_arg, |r| {
                        r.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(hint)
                                .child(ui::regular_input(&arg)),
                        )
                    })
                    .child(
                        ui::regular_button(Button::new("board-poll-add"))
                            .label(if edit_id.is_some() {
                                tr("保存请求", "Save request")
                            } else {
                                tr("添加请求", "Add request")
                            })
                            .disabled(slot.is_none())
                            .on_click(move |_, _, cx| {
                                let ms = interval.read(cx).value().trim().parse::<u64>().ok();
                                let raw = arg.read(cx).value().to_string();
                                let mqtt_topic = topic.read(cx).value().to_string();
                                let mqtt_qos = qos.read(cx).value().trim().parse::<u8>().ok();
                                let _ = view.update(cx, |a, cx| {
                                    let w = &mut a.dashboard;
                                    if w.doc.board_id != owner {
                                        return;
                                    }
                                    let mut doc = w.doc.clone();
                                    let id = edit_id.unwrap_or_else(|| {
                                        doc.acquisitions
                                            .iter()
                                            .map(|d| d.id)
                                            .max()
                                            .unwrap_or(0)
                                            .saturating_add(1)
                                    });
                                    let def = slot.zip(ms).and_then(|(slot, interval_ms)| {
                                        Some(Definition {
                                            id,
                                            slot,
                                            interval_ms,
                                            action: if matches!(mode, 11 | 12) {
                                                Action::MqttPublish {
                                                    topic: mqtt_topic.clone(),
                                                    qos: mqtt_qos?,
                                                    hex: mode == 12,
                                                    payload: raw.clone(),
                                                }
                                            } else {
                                                parse(mode, &raw, w.polling.draft_path.clone())?
                                            },
                                        })
                                    });
                                    w.polling.invalid = true;
                                    if let Some(def) = def
                                        && def.valid()
                                        && !doc.acquisitions.iter().any(|d| {
                                            d.id != id
                                                && d.slot == def.slot
                                                && d.action.same(&def.action)
                                        })
                                    {
                                        let unchanged = doc.acquisitions.iter().any(|d| d == &def);
                                        doc.acquisitions.retain(|d| d.id != id);
                                        doc.acquisitions.push(def);
                                        w.polling.invalid = !unchanged && !w.commit(doc);
                                        if !w.polling.invalid {
                                            if !unchanged {
                                                w.stop_acquisition_rule(id);
                                            }
                                            w.polling.edit = None;
                                            w.polling.edit_revision =
                                                w.polling.edit_revision.wrapping_add(1);
                                        }
                                    }
                                    cx.notify()
                                });
                            }),
                    ),
            )
    }
}
#[test]
fn typed_inputs_validate() {
    assert!(parse(8, "1 3 0 2 1000", None).unwrap().valid());
    assert!(!parse(8, "1 6 0 2 1000", None).unwrap().valid());
    assert!(parse(4, "1 2 3", None).is_none());
    assert!(
        parse(0, "  A ", None)
            == Some(Action::RawText {
                payload: "  A ".into()
            })
    );
}

#[test]
fn board_persists_definitions_without_live_execution_and_accepts_old_layouts() {
    let mut doc = Board::default();
    let mut old = serde_json::to_value(&doc).unwrap();
    old.as_object_mut().unwrap().remove("acquisitions");
    assert!(
        serde_json::from_value::<Board>(old)
            .unwrap()
            .acquisitions
            .is_empty()
    );
    doc.slots.push(Slot {
        id: 1,
        label: "bench".into(),
        protocol: "gh-rpc".into(),
        protocol_version: Some(1),
        max_age_ms: None,
    });
    let d = Definition {
        id: 1,
        slot: 1,
        interval_ms: 500,
        action: Action::RpcLink { kind: 0 },
    };
    doc.acquisitions.push(d.clone());
    assert!(doc.valid());
    let text = serde_json::to_string(&doc).unwrap();
    let loaded = serde_json::from_str::<Board>(&text).unwrap();
    assert_eq!(loaded.acquisitions, vec![d.clone()]);
    let mut w = Workspace::default();
    assert!(w.open(loaded));
    assert_eq!(w.acquisition_state(d.id), None);
    let mut dup = d.clone();
    dup.id = 2;
    doc.acquisitions.push(dup);
    assert!(!doc.valid());
    doc.acquisitions.pop();
    doc.acquisitions[0].interval_ms = 0;
    assert!(!doc.valid());
}

#[test]
fn background_acquisition_on_open_tabs_survives_pinned_view_and_close_is_scoped() {
    use janus_services::{AppEvent, AppService, EventFilter};
    use std::{
        io::Read,
        net::{TcpListener, TcpStream},
        thread,
        time::Duration,
    };
    fn connect(app: &mut AppService) -> (sources::Target, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_nonblocking(true).unwrap();
        let binding = app
            .bind_protocol(app.stream_binding(id).unwrap(), "wave-text", 1, None)
            .unwrap();
        (sources::Target::read(app, binding).unwrap(), peer)
    }
    fn drain(peer: &mut TcpStream, into: &mut Vec<u8>) {
        let mut buf = [0u8; 64];
        loop {
            match peer.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => into.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("{e}"),
            }
        }
    }
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all());
    let (a, mut a_peer) = connect(&mut app);
    let (b, mut b_peer) = connect(&mut app);
    let mut w = Workspace::default();
    let open = |w: &mut Workspace, target: sources::Target, payload: &str| {
        assert!(w.open(Board::default()));
        w.editing = true;
        w.attach(&app, target, None);
        let def = Definition {
            id: 1,
            slot: 1,
            interval_ms: 100,
            action: Action::RawText {
                payload: payload.into(),
            },
        };
        let mut doc = w.doc.clone();
        doc.acquisitions.push(def.clone());
        assert!(w.commit(doc));
        let src = source(w, &def).unwrap();
        assert!(w.start_acquisition_rule(def, src, Instant::now()));
        w.shell_tabs(true).selected.unwrap()
    };
    let a_tab = open(&mut w, a, "A");
    let b_tab = open(&mut w, b, "B");
    assert_ne!(a_tab, b_tab);
    w.select_shell_tab(None, &app);
    assert!(w.shell_tabs(true).selected.is_none());
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut pump = |w: &mut Workspace, app: &mut AppService, l: &mut Vec<u8>, r: &mut Vec<u8>| {
        app.pump();
        for event in events.try_iter() {
            if let AppEvent::Transport { session, event, .. } = event {
                w.observe_acquisition(session, &event, Instant::now());
            }
        }
        w.tick_acquisition(app, Instant::now());
        drain(&mut a_peer, l);
        drain(&mut b_peer, r);
        thread::sleep(Duration::from_millis(5));
    };
    let until = Instant::now() + Duration::from_secs(3);
    while left.len() < 3 || right.len() < 3 {
        pump(&mut w, &mut app, &mut left, &mut right);
        assert!(
            Instant::now() < until,
            "offscreen acquisition stopped: {left:?}, {right:?}"
        );
    }
    assert!(left.iter().all(|x| *x == b'A') && right.iter().all(|x| *x == b'B'));
    w.select_shell_tab(Some(b_tab), &app);
    assert!(matches!(
        w.acquisition_state(1),
        Some(State::Waiting | State::Pending)
    ));
    assert!(w.finish_tab_close(a_tab, &app, true));
    let until = Instant::now() + Duration::from_millis(160);
    while Instant::now() < until {
        pump(&mut w, &mut app, &mut left, &mut right);
    }
    let stopped = left.len();
    let prior_right = right.len();
    let until = Instant::now() + Duration::from_millis(350);
    while Instant::now() < until {
        pump(&mut w, &mut app, &mut left, &mut right);
    }
    assert_eq!(left.len(), stopped);
    assert!(right.len() > prior_right);
    w.stop_acquisition();
    assert_eq!(w.acquisition_state(1), Some(State::Stopped));
}
