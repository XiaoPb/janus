//! Explicit setup for a native RTT session. Rendering never scans or opens a probe.
use super::*;
use janus_services::rtt::{Catalog, Config, Location, ProbeChoice, ProbeId};

pub(crate) struct Draft {
    pub mode_usb: bool,
    pub defmt: bool,
    scanning: bool,
    scanned: bool,
    reading_channels: bool,
    catalog: Option<(Config, Catalog)>,
    probes: Vec<ProbeChoice>,
    probe: Option<ProbeId>,
    chip: Entity<InputState>,
    core: Entity<InputState>,
    location: Entity<InputState>,
    up: Entity<InputState>,
    extra_up: Entity<InputState>,
    down: Entity<InputState>,
}

impl Draft {
    pub fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let mut input =
            |value: &'static str| cx.new(|cx| InputState::new(w, cx).default_value(value));
        Self {
            mode_usb: false,
            defmt: false,
            scanning: false,
            scanned: false,
            reading_channels: false,
            catalog: None,
            probes: Vec::new(),
            probe: None,
            chip: input(""),
            core: input("0"),
            location: input(""),
            up: input("0"),
            extra_up: input(""),
            down: input(""),
        }
    }

    fn target(&self, cx: &Cx<'_>) -> Option<Config> {
        let chip = self.chip.read(cx).value().trim().to_owned();
        if chip.is_empty() {
            return None;
        }
        Some(Config {
            probe: self.probe.clone()?,
            chip,
            core: self.core.read(cx).value().trim().parse().ok()?,
            location: parse_location(self.location.read(cx).value().trim())?,
            up: None,
            additional_up: Vec::new(),
            down: None,
        })
    }

    pub fn config(&self, cx: &Cx<'_>) -> Option<Config> {
        if self.scanning || self.reading_channels {
            return None;
        }
        let mut target = self.target(cx)?;
        target.up = optional_channel(self.up.read(cx).value().trim())?;
        target.down = optional_channel(self.down.read(cx).value().trim())?;
        let extra = self.extra_up.read(cx).value();
        target.additional_up = parse_extra_up(extra.trim())?;
        (target.up.is_some() || target.down.is_some() || !target.additional_up.is_empty())
            .then_some(target)
    }

    fn channel_catalog(&self, cx: &Cx<'_>) -> Option<&Catalog> {
        let (key, catalog) = self.catalog.as_ref()?;
        self.target(cx)
            .as_ref()
            .filter(|draft| same_target(draft, key))
            .map(|_| catalog)
    }

    fn channel_select(
        &self,
        label: &'static str,
        is_up: bool,
        en: bool,
        cx: &mut Cx<'_>,
    ) -> Option<Div> {
        let catalog = self.channel_catalog(cx)?;
        let channels = if is_up { &catalog.up } else { &catalog.down };
        let field = if is_up { &self.up } else { &self.down };
        let skip = if en { "Disabled" } else { "禁用" };
        let options = std::iter::once((None, skip.to_owned()))
            .chain(channels.iter().filter_map(|channel| {
                let n = u8::try_from(channel.number).ok()?;
                let name = channel.name.as_deref().unwrap_or("");
                Some((Some(n), format!("{n} · {name} · {} B", channel.capacity)))
            }))
            .collect::<Vec<_>>();
        let selected = optional_channel(field.read(cx).value().trim())
            .filter(|id| options.iter().any(|(option, _)| option == id));
        Some(crate::pages::choice::select(
            if is_up {
                "rtt-up-list"
            } else {
                "rtt-down-list"
            },
            label,
            label,
            selected,
            options,
            move |app, channel, window, cx| {
                let Some(net) = app.devices_ui.network.as_ref() else {
                    return;
                };
                let Some(draft) = net.rtt_usb.as_ref() else {
                    return;
                };
                if app.route != Route::Rtt
                    || app.devices_ui.active_tab("rtt").is_some()
                    || !draft.mode_usb
                    || draft.reading_channels
                    || net.busy.contains(&Route::Rtt)
                    || !draft.channel_catalog(cx).is_some_and(|catalog| {
                        channel.is_none_or(|n| {
                            let channels = if is_up { &catalog.up } else { &catalog.down };
                            channels.iter().any(|c| c.number == usize::from(n))
                        })
                    })
                {
                    return;
                }
                let field = if is_up { &draft.up } else { &draft.down };
                field.update(cx, |input, cx| {
                    input.set_value(
                        channel.map(|n| n.to_string()).unwrap_or_default(),
                        window,
                        cx,
                    )
                });
                cx.notify();
            },
            cx,
        ))
    }

    pub fn page(&self, busy: bool, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
        let w = |zh, english| if en { english } else { zh };
        let busy = busy || self.reading_channels;
        let field = |label: &'static str, value: &Entity<InputState>| {
            col()
                .flex_1()
                .min_w_0()
                .gap(px(space::INSET))
                .child(text(label, t.ink_muted))
                .child(
                    crate::ui::regular_input(value)
                        .aria_label(label)
                        .disabled(busy),
                )
        };
        let probe_label = w("USB 探针", "USB probe");
        let select = crate::pages::choice::select(
            "rtt-probe",
            probe_label,
            w("选择探针", "Select probe"),
            self.probe.clone(),
            self.probes
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect(),
            |app, probe, _, cx| {
                if let Some(draft) = app
                    .devices_ui
                    .network
                    .as_mut()
                    .and_then(|net| net.rtt_usb.as_mut())
                    && draft.probes.iter().any(|p| p.id == probe)
                {
                    draft.probe = Some(probe);
                    cx.notify();
                }
            },
            cx,
        );
        let scan = crate::ui::regular_button(Button::new("rtt-scan-usb"))
            .label(w("扫描探针", "Scan probes"))
            .disabled(busy || self.scanning)
            .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                app.scan_rtt_probes(cx)
            }));
        let up_label = w("Up 通道", "Up channel");
        let down_label = w("Down 通道", "Down channel");
        let up = self
            .channel_select(up_label, true, en, cx)
            .unwrap_or_else(|| field(up_label, &self.up));
        let down = self
            .channel_select(down_label, false, en, cx)
            .unwrap_or_else(|| field(down_label, &self.down));
        let decode = crate::ui::regular_button(Button::new("rtt-defmt-config")).label("defmt");
        let decode = if self.defmt { decode.primary() } else { decode };
        let decode =
            decode
                .disabled(busy)
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    if let Some(net) = app.devices_ui.network.as_mut()
                        && !net.busy.contains(&Route::Rtt)
                        && let Some(draft) = net.rtt_usb.as_mut()
                        && draft.mode_usb
                        && !draft.reading_channels
                    {
                        draft.defmt = !draft.defmt;
                        cx.notify();
                    }
                }));
        let inspect = crate::ui::regular_button(Button::new("rtt-read-channels"))
            .label(w("读取通道", "Read channels"))
            .disabled(busy || self.scanning || self.probe.is_none())
            .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                app.inspect_rtt_channels(cx)
            }));
        col()
            .gap(px(space::FORM_GAP))
            .child(
                line()
                    .gap(px(space::MD))
                    .child(div().flex_1().min_w_0().child(select))
                    .child(scan),
            )
            .children(
                (self.scanned && self.probes.is_empty() && !self.scanning)
                    .then(|| text(w("未找到可用探针", "No available probes"), t.ink_muted)),
            )
            .child(
                line()
                    .gap(px(space::MD))
                    .child(field(w("芯片型号", "Target chip"), &self.chip))
                    .child(field(w("核编号", "Core index"), &self.core)),
            )
            .child(
                line()
                    .gap(px(space::MD))
                    .child(field(
                        w(
                            "控制块地址（0x…）或 ELF 路径",
                            "Control block address (0x…) or ELF path",
                        ),
                        &self.location,
                    ))
                    .child(
                        crate::ui::regular_button(Button::new("rtt-open-elf"))
                            .label(w("选择 ELF", "Choose ELF"))
                            .disabled(busy)
                            .on_click(JanusApp::window_listener(cx, |app, _, window, cx| {
                                app.pick_rtt_elf(window, cx)
                            })),
                    ),
            )
            .child(
                line()
                    .gap(px(space::MD))
                    .child(div().flex_1().min_w_0().child(up))
                    .child(div().flex_1().min_w_0().child(down))
                    .child(inspect),
            )
            .child(field(
                w(
                    "额外 Up 通道（逗号分隔）",
                    "Additional Up channels (comma-separated)",
                ),
                &self.extra_up,
            ))
            .child(
                line().justify_end().gap(px(space::SM)).child(decode).child(
                    crate::ui::regular_button(Button::new("network-rtt-usb"))
                        .primary()
                        .label(w("连接 RTT", "Connect RTT"))
                        .disabled(busy || self.scanning || self.probe.is_none())
                        .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                            app.connect_network(Route::Rtt, false, cx)
                        })),
                ),
            )
            .into_any_element()
    }
}

fn same_target(a: &Config, b: &Config) -> bool {
    a.probe == b.probe && a.chip == b.chip && a.core == b.core && a.location == b.location
}

fn parse_extra_up(value: &str) -> Option<Vec<u8>> {
    if value.is_empty() {
        return Some(Vec::new());
    }
    value
        .split(',')
        .map(|number| number.trim().parse().ok())
        .collect()
}

fn optional_channel(value: &str) -> Option<Option<u8>> {
    if value.is_empty() {
        Some(None)
    } else {
        value.parse().ok().map(Some)
    }
}

fn parse_location(value: &str) -> Option<Location> {
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok().map(Location::Address)
    } else {
        let path = std::path::PathBuf::from(value);
        path.is_absolute().then_some(Location::Elf(path))
    }
}

impl JanusApp {
    pub(crate) fn set_rtt_usb_mode(&mut self, usb: bool, cx: &mut Cx<'_>) {
        if self.route != Route::Rtt || self.devices_ui.active_tab("rtt").is_some() {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        if net.busy.contains(&Route::Rtt) {
            return;
        }
        if let Some(draft) = net.rtt_usb.as_mut() {
            draft.mode_usb = usb;
            net.errors.remove(&Route::Rtt);
            cx.notify();
        }
    }

    fn pick_rtt_elf(&mut self, window: &mut Window, cx: &mut Cx<'_>) {
        let Some(net) = self.devices_ui.network.as_ref() else {
            return;
        };
        let Some(draft) = net.rtt_usb.as_ref().filter(|d| d.mode_usb) else {
            return;
        };
        if self.route != Route::Rtt
            || self.devices_ui.active_tab("rtt").is_some()
            || net.busy.contains(&Route::Rtt)
        {
            return;
        }
        let field = draft.location.clone();
        let original = field.read(cx).value();
        let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut files))) = picker.await
                && let Some(path) = files.pop()
            {
                let _ = this.update_in(cx, |app, window, cx| {
                    if app.route == Route::Rtt
                        && app.devices_ui.active_tab("rtt").is_none()
                        && app.devices_ui.network.as_ref().is_some_and(|net| {
                            !net.busy.contains(&Route::Rtt)
                                && net
                                    .rtt_usb
                                    .as_ref()
                                    .is_some_and(|d| d.mode_usb && d.location == field)
                        })
                        && field.read(cx).value() == original
                    {
                        field.update(cx, |input, cx| {
                            input.set_value(path.to_string_lossy().into_owned(), window, cx)
                        });
                    }
                });
            }
        })
        .detach();
    }

    fn inspect_rtt_channels(&mut self, cx: &mut Cx<'_>) {
        if self.route != Route::Rtt || self.devices_ui.active_tab("rtt").is_some() {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        let Some(draft) = net.rtt_usb.as_mut() else {
            return;
        };
        if !draft.mode_usb
            || draft.scanning
            || draft.reading_channels
            || net.busy.contains(&Route::Rtt)
        {
            return;
        }
        let Some(target) = draft.target(cx) else {
            net.errors.insert(Route::Rtt, UiNotice::RttUsbInvalid);
            cx.notify();
            return;
        };
        draft.reading_channels = true;
        net.errors.remove(&Route::Rtt);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let config = target.clone();
            let result = cx
                .background_executor()
                .spawn(async move { janus_services::rtt::inspect(&config) })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(net) = app.devices_ui.network.as_mut() else {
                    return;
                };
                let Some(draft) = net.rtt_usb.as_mut() else {
                    return;
                };
                draft.reading_channels = false;
                if draft.mode_usb
                    && draft
                        .target(cx)
                        .is_some_and(|current| same_target(&current, &target))
                {
                    match result {
                        Ok(catalog) => draft.catalog = Some((target, catalog)),
                        Err(_) => {
                            draft.catalog = None;
                            net.errors.insert(Route::Rtt, UiNotice::RttConnectionFailed);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn scan_rtt_probes(&mut self, cx: &mut Cx<'_>) {
        if self.route != Route::Rtt || self.devices_ui.active_tab("rtt").is_some() {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        let Some(draft) = net.rtt_usb.as_mut() else {
            return;
        };
        if !draft.mode_usb || draft.scanning || net.busy.contains(&Route::Rtt) {
            return;
        }
        draft.scanning = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let probes = cx
                .background_executor()
                .spawn(async { janus_services::rtt::list_probes() })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Some(draft) = app
                    .devices_ui
                    .network
                    .as_mut()
                    .and_then(|net| net.rtt_usb.as_mut())
                else {
                    return;
                };
                draft.scanning = false;
                draft.scanned = true;
                if draft
                    .probe
                    .as_ref()
                    .is_some_and(|selected| !probes.iter().any(|p| &p.id == selected))
                {
                    draft.probe = None;
                }
                draft.probes = probes;
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_draft_parse_distinguishes_address_elf_and_disabled_channel() {
        assert!(matches!(
            parse_location("0x20000300"),
            Some(Location::Address(0x20000300))
        ));
        assert!(parse_location("0xZZ").is_none());
        assert!(parse_location("relative.elf").is_none());
        assert_eq!(optional_channel(""), Some(None));
        assert_eq!(optional_channel("2"), Some(Some(2)));
        assert_eq!(optional_channel("256"), None);
        assert_eq!(parse_extra_up("1, 3"), Some(vec![1, 3]));
        assert_eq!(parse_extra_up("1,,3"), None);
    }
}
