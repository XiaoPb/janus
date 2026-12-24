//! Explicit setup for a native RTT session. Rendering never scans or opens a probe.
use super::*;
use gpui_kit::{
    Anchor, App,
    component::{
        checkbox::Checkbox,
        menu::{DropdownMenu, PopupMenuItem},
        popover::Popover,
    },
    relative,
};
use janus_services::rtt::{
    Backend, Catalog, Config, DEFAULT_SPEED_KHZ, Location, MAX_CATALOG_CHANNELS, MAX_SELECTED_UP,
    MAX_SPEED_KHZ, MIN_SPEED_KHZ, ProbeChoice, ProbeId, RateInfo,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Auto,
    ProbeRs,
    SeggerNative,
    Bridge,
}
impl Mode {
    pub(crate) fn is_usb(self) -> bool {
        self != Self::Bridge
    }
    pub(crate) fn available(self) -> bool {
        self != Self::SeggerNative || janus_services::rtt::vendor_backend_available()
    }
    fn backend(self) -> Option<Backend> {
        match self {
            Self::Auto => Some(Backend::Auto),
            Self::ProbeRs => Some(Backend::ProbeRs),
            Self::SeggerNative => Some(Backend::SeggerNative),
            Self::Bridge => None,
        }
    }
    fn permits_target(self, core: usize, location: &Location) -> bool {
        match self {
            Self::Bridge => false,
            Self::SeggerNative => {
                core == 0
                    && matches!(location, Location::Address(addr) if *addr != 0 && *addr % 4 == 0 && u32::try_from(*addr).is_ok())
            }
            _ => true,
        }
    }
    pub(crate) fn label(self, en: bool) -> &'static str {
        match (self, en) {
            (Self::Auto, true) => "Auto USB",
            (Self::Auto, false) => "USB 自动",
            (Self::ProbeRs, _) => "probe-rs",
            (Self::SeggerNative, true) => "SEGGER Native",
            (Self::SeggerNative, false) => "SEGGER 原厂",
            (Self::Bridge, true) => "J-Link Bridge",
            (Self::Bridge, false) => "J-Link 桥接",
        }
    }
}
pub(crate) struct Draft {
    pub mode: Mode,
    pub defmt: bool,
    initial_scan_queued: bool,
    scanning: bool,
    scanned: bool,
    reading_channels: bool,
    catalog: Option<(Config, Catalog)>,
    probes: Vec<ProbeChoice>,
    probe: Option<ProbeId>,
    chip: Entity<InputState>,
    core: Entity<InputState>,
    speed: Entity<InputState>,
    location: Entity<InputState>,
    elf: ElfSelection,
    up: Entity<InputState>,
    extra_up: Entity<InputState>,
    down: Entity<InputState>,
    _target_inputs: Vec<gpui_kit::Subscription>,
    extra_open: bool,
}

#[derive(Default)]
enum ElfSelection {
    #[default]
    None,
    Pending,
    Resolved {
        path: std::path::PathBuf,
        address: u64,
    },
    Cancelled,
    Failed,
}

impl ElfSelection {
    fn pending(&self) -> bool {
        matches!(self, Self::Pending)
    }

    fn source(&self, value: &str) -> Option<&std::path::Path> {
        match self {
            Self::Resolved { path, address }
                if parse_location(value.trim()) == Some(Location::Address(*address)) =>
            {
                Some(path)
            }
            _ => None,
        }
    }

    fn changed(&mut self, value: &str) {
        if !self.pending()
            && self.source(value).is_none()
            && (matches!(self, Self::Resolved { .. }) || value.trim() != "0x")
        {
            *self = Self::None;
        }
    }
}

fn address_text(address: u64) -> String {
    format!("0x{address:08X}")
}

fn firmware_file(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("elf") || ext.eq_ignore_ascii_case("axf"))
}

fn resolve_firmware(path: std::path::PathBuf) -> ElfSelection {
    if firmware_file(&path)
        && path.is_file()
        && let Ok(address) = janus_services::rtt::resolve_elf_address(&path)
    {
        return ElfSelection::Resolved { path, address };
    }
    ElfSelection::Failed
}
impl Draft {
    pub fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let mut input = |value: String| cx.new(|cx| InputState::new(w, cx).default_value(value));
        let chip = input("".into());
        let core = input("0".into());
        let speed = input(if DEFAULT_SPEED_KHZ == 0 {
            "Auto".into()
        } else {
            DEFAULT_SPEED_KHZ.to_string()
        });
        let location = input("Auto".into());
        let up = input("0".into());
        let extra_up = input("".into());
        let down = input("".into());
        let mut _target_inputs = [&chip, &core, &speed]
            .into_iter()
            .map(|field| {
                cx.subscribe(field, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
            })
            .collect::<Vec<_>>();
        _target_inputs.push(
            cx.subscribe(&location, |app, source, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = source.read(cx).value();
                    if let Some(draft) = app
                        .devices_ui
                        .network
                        .as_mut()
                        .and_then(|net| net.rtt_usb.as_mut())
                        && draft.location == source
                    {
                        draft.elf.changed(&value);
                    }
                    cx.notify();
                }
            }),
        );
        Self {
            mode: Mode::Auto,
            defmt: false,
            initial_scan_queued: false,
            scanning: false,
            scanned: false,
            reading_channels: false,
            catalog: None,
            probes: Vec::new(),
            probe: None,
            chip,
            core,
            speed,
            location,
            elf: ElfSelection::None,
            up,
            extra_up,
            down,
            _target_inputs,
            extra_open: false,
        }
    }

    fn needs_initial_scan(&self) -> bool {
        self.mode.is_usb() && !self.scanning && !self.scanned && !self.reading_channels
    }

    fn queue_initial_scan(&mut self) -> bool {
        if self.initial_scan_queued || !self.needs_initial_scan() {
            return false;
        }
        self.initial_scan_queued = true;
        true
    }

    fn take_initial_scan(&mut self) -> bool {
        std::mem::take(&mut self.initial_scan_queued) && self.needs_initial_scan()
    }

    pub(super) fn resolved_elf(&self, cx: &App) -> Option<&std::path::Path> {
        self.elf.source(&self.location.read(cx).value())
    }

    fn target(&self, cx: &App) -> Option<Config> {
        if self.elf.pending() {
            return None;
        }
        let chip = self.chip.read(cx).value().trim().to_owned();
        if chip.is_empty() {
            return None;
        }
        let core = self.core.read(cx).value().trim().parse().ok()?;
        let location = parse_location(self.location.read(cx).value().trim())?;
        let probe = self.probe.clone()?;
        if !self.mode.available()
            || !self.mode.permits_target(core, &location)
            || (self.mode == Mode::SeggerNative && !probe.supports_vendor_native())
        {
            return None;
        }
        Some(Config {
            backend: self.mode.backend()?,
            probe,
            chip,
            core,
            speed_khz: parse_speed(self.speed.read(cx).value().trim())?,
            location,
            up: None,
            additional_up: Vec::new(),
            down: None,
            allow_vendor_fallback: self.mode != Mode::ProbeRs,
        })
    }

    pub(crate) fn mode_busy(&self) -> bool {
        self.scanning || self.reading_channels || self.elf.pending()
    }

    pub fn config(&self, cx: &Cx<'_>) -> Option<Config> {
        if self.scanning || self.reading_channels {
            return None;
        }
        let mut target = self.target(cx)?;
        target.up = optional_channel(self.up.read(cx).value().trim())?;
        target.down = optional_channel(self.down.read(cx).value().trim())?;
        let extra = self.extra_up.read(cx).value();
        target.additional_up = distinct_extra_up(parse_extra_up(extra.trim())?, target.up);
        if !selected_up_within_budget(target.up, &target.additional_up) {
            return None;
        }
        (target.up.is_some() || target.down.is_some() || !target.additional_up.is_empty())
            .then_some(target)
    }

    fn channel_catalog(&self, cx: &App) -> Option<&Catalog> {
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
                let n = u8::try_from(channel.number)
                    .ok()
                    .filter(|n| usize::from(*n) < MAX_CATALOG_CHANNELS)?;
                Some((Some(n), channel_label(channel)))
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
                    || !draft.mode.is_usb()
                    || draft.reading_channels
                    || draft.elf.pending()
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
        let w = move |zh, english| if en { english } else { zh };
        let busy = busy || self.reading_channels || self.elf.pending();
        let invalid_speed = parse_speed(self.speed.read(cx).value().trim()).is_none();
        let native = self.mode == Mode::SeggerNative;
        let invalid_location =
            parse_location(self.location.read(cx).value().trim()).is_none_or(|location| {
                self.core
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .ok()
                    .is_none_or(|core| !self.mode.permits_target(core, &location))
            });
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
        let chip_label = w("芯片型号", "Target chip");
        let chip_input = self.chip.clone();
        let chip_menu = Button::new("rtt-chip-choices")
            .ghost()
            .xsmall()
            .child(Icon::new(IconId::Expand).size(px(12.)))
            .accessibility_label(w("搜索芯片", "Search chips"))
            .disabled(busy)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
                let options = janus_services::rtt::chip_choices(&chip_input.read(cx).value());
                menu = menu.scrollable(true).max_h(px(240.));
                for name in options {
                    let field = chip_input.clone();
                    menu = menu.item(PopupMenuItem::new(name.clone()).on_click(
                        move |_, window, cx| {
                            field.update(cx, |input, cx| input.set_value(name.clone(), window, cx))
                        },
                    ));
                }
                menu
            });
        let chip = col()
            .flex_1()
            .min_w_0()
            .gap(px(space::INSET))
            .child(text(chip_label, t.ink_muted))
            .child(
                crate::ui::regular_input(&self.chip)
                    .aria_label(chip_label)
                    .disabled(busy)
                    .suffix(chip_menu),
            );
        let speed_label = w("调试速率 (kHz)", "Debug speed (kHz)");
        let speed_input = self.speed.clone();
        let speed_menu = completion_trigger("rtt-speed-presets", speed_label, busy)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
                let current = parse_speed(speed_input.read(cx).value().trim());
                for (rate, label) in SPEED_PRESETS {
                    let input = speed_input.clone();
                    menu = menu.item(
                        PopupMenuItem::new(label)
                            .checked(current == Some(rate))
                            .on_click(move |_, window, cx| {
                                input.update(cx, |input, cx| input.set_value(label, window, cx))
                            }),
                    );
                }
                menu
            });
        let speed = input_column(speed_label, t).child(
            crate::ui::regular_input(&self.speed)
                .aria_label(speed_label)
                .disabled(busy)
                .suffix(speed_menu),
        );
        let location_input = self.location.clone();
        let location_label = w("控制块地址", "Control block address");
        let open_file = cx.entity().downgrade();
        let elf_selected = self.resolved_elf(cx).is_some();
        let location_menu = completion_trigger("rtt-location-presets", location_label, busy)
            .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, cx| {
                let current = parse_location(location_input.read(cx).value().trim());
                let auto = location_input.clone();
                let quick = location_input.clone();
                let manual = location_input.clone();
                let file = open_file.clone();
                if !native {
                    menu = menu.item(
                        PopupMenuItem::new("Auto")
                            .checked(current == Some(Location::Auto))
                            .on_click(move |_, window, cx| {
                                auto.update(cx, |input, cx| input.set_value("Auto", window, cx))
                            }),
                    );
                    let quick_label = w("快速定位", "Quick locate");
                    menu = menu.item(
                        PopupMenuItem::new(quick_label)
                            .checked(current == Some(Location::Quick))
                            .on_click(move |_, window, cx| {
                                quick.update(cx, |input, cx| {
                                    input.set_value(quick_label, window, cx)
                                })
                            }),
                    );
                }
                menu = menu.item(
                    PopupMenuItem::new(w("手动输入 (0x…)", "Enter hex address (0x…)"))
                        .checked(!elf_selected && matches!(current, Some(Location::Address(_))))
                        .on_click(move |_, window, cx| {
                            manual.update(cx, |input, cx| {
                                if elf_selected
                                    || !matches!(
                                        parse_location(input.value().trim()),
                                        Some(Location::Address(_))
                                    )
                                {
                                    input.set_value("0x", window, cx);
                                }
                                input.focus(window, cx);
                            })
                        }),
                );
                menu.item(
                    PopupMenuItem::new(w("选择 ELF/AXF", "Choose ELF/AXF"))
                        .checked(elf_selected)
                        .on_click(move |_, window, cx| {
                            let _ = file.update(cx, |app, cx| app.pick_rtt_elf(window, cx));
                        }),
                )
            });
        let location = input_column(location_label, t).child(
            crate::ui::regular_input(&self.location)
                .aria_label(location_label)
                .disabled(busy)
                .suffix(location_menu),
        );
        let location = location.children((native && invalid_location).then(|| {
            text(
                w(
                    "原厂后端需要核 0 和明确地址",
                    "Native requires core 0 and an explicit address",
                ),
                t.danger,
            )
        }));
        let location = location.children(match &self.elf {
            ElfSelection::Pending => Some(text(
                w("正在读取 ELF/AXF…", "Reading ELF/AXF…"),
                t.ink_muted,
            )),
            ElfSelection::Cancelled => {
                Some(text(w("已取消选择", "Selection cancelled"), t.ink_muted))
            }
            _ => None,
        });
        let extra_label = w("额外 Up 通道", "Additional Up channels");
        let up_input = optional_channel(self.up.read(cx).value().trim());
        let primary = up_input.flatten();
        let selected = parse_extra_up(self.extra_up.read(cx).value().trim());
        let invalid_channels = up_input.is_none()
            || optional_channel(self.down.read(cx).value().trim()).is_none()
            || !selected
                .as_ref()
                .is_some_and(|extra| selected_up_within_budget(primary, extra));
        let catalog = self.channel_catalog(cx);
        let extra_trigger = completion_trigger(
            "rtt-extra-up-menu",
            w("选择额外 Up 通道", "Select additional Up channels"),
            busy || catalog.is_none() || selected.is_none(),
        );
        let mut extra_popup = Popover::new("rtt-extra-up-popup")
            .anchor(Anchor::TopRight)
            .trigger(extra_trigger)
            .open(self.extra_open && !busy && catalog.is_some() && selected.is_some())
            .on_open_change(JanusApp::window_listener(cx, |app, open: &bool, _, cx| {
                if let Some(draft) = app
                    .devices_ui
                    .network
                    .as_mut()
                    .and_then(|net| net.rtt_usb.as_mut())
                {
                    draft.extra_open = *open;
                    cx.notify();
                }
            }));
        if let (Some(catalog), Some(selected)) = (catalog, selected) {
            let mut options = col()
                .id("rtt-extra-up-choices")
                .max_h(px(220.))
                .overflow_y_scroll();
            for ch in &catalog.up {
                let Ok(number) = u8::try_from(ch.number) else {
                    continue;
                };
                if usize::from(number) >= MAX_CATALOG_CHANNELS {
                    continue;
                }
                let mut label = channel_label(ch);
                if primary == Some(number) {
                    label.push_str(w(" · 主通道", " · Primary"));
                }
                options = options.child(
                    Checkbox::new(format!("rtt-extra-up-{number}"))
                        .label(label)
                        .checked(primary == Some(number) || selected.contains(&number))
                        .disabled(
                            primary == Some(number)
                                || (!selected.contains(&number)
                                    && selected_up_count(primary, &selected) >= MAX_SELECTED_UP),
                        )
                        .on_change(JanusApp::window_listener(cx, move |app, _, window, cx| {
                            let Some(net) = app.devices_ui.network.as_ref() else {
                                return;
                            };
                            let Some(draft) = net.rtt_usb.as_ref() else {
                                return;
                            };
                            if app.route != Route::Rtt
                                || !draft.mode.is_usb()
                                || draft.reading_channels
                                || draft.elf.pending()
                                || net.busy.contains(&Route::Rtt)
                                || draft.channel_catalog(cx).is_none()
                            {
                                return;
                            }
                            let primary =
                                optional_channel(draft.up.read(cx).value().trim()).flatten();
                            let Some(current) =
                                parse_extra_up(draft.extra_up.read(cx).value().trim())
                            else {
                                return;
                            };
                            let Some(next) = toggle_extra_up(current, primary, number) else {
                                return;
                            };
                            draft.extra_up.clone().update(cx, |input, cx| {
                                input.set_value(
                                    next.iter()
                                        .map(u8::to_string)
                                        .collect::<Vec<_>>()
                                        .join(", "),
                                    window,
                                    cx,
                                )
                            });
                            cx.notify();
                        })),
                );
            }
            extra_popup = extra_popup.child(div().min_w(px(168.)).child(options));
        }
        let extra = input_column(extra_label, t).child(
            crate::ui::regular_input(&self.extra_up)
                .aria_label(extra_label)
                .disabled(busy)
                .suffix(extra_popup),
        ).children(invalid_channels.then(|| {
            let maximum_index = MAX_CATALOG_CHANNELS - 1;
            let message = if en {
                format!("Check channel indices (0–{maximum_index}); at most {MAX_SELECTED_UP} selected Up channels including the primary.")
            } else {
                format!("检查通道编号（0–{maximum_index}）；Up 通道最多启用 {MAX_SELECTED_UP} 个（含主通道）。")
            };
            text(message,t.danger)
        }));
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
            .label(if self.scanning {
                w("扫描中…", "Scanning…")
            } else {
                w("扫描探针", "Scan probes")
            })
            .disabled(busy || self.scanning)
            .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                app.scan_rtt_probes(cx)
            }));
        let up_label = w("Up 通道", "Up channel");
        let down_label = w("Down 通道", "Down channel");
        let channel_input = |label: &'static str, value: &Entity<InputState>| {
            crate::ui::regular_input(value)
                .aria_label(label)
                .disabled(busy)
                .into_any_element()
        };
        let up = self
            .channel_select(up_label, true, en, cx)
            .map(IntoElement::into_any_element)
            .unwrap_or_else(|| channel_input(up_label, &self.up));
        let down = self
            .channel_select(down_label, false, en, cx)
            .map(IntoElement::into_any_element)
            .unwrap_or_else(|| channel_input(down_label, &self.down));
        let decode = crate::ui::regular_button(Button::new("rtt-defmt-config")).label("defmt");
        let decode = if self.defmt { decode.primary() } else { decode };
        let decode =
            decode
                .disabled(busy)
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    if let Some(net) = app.devices_ui.network.as_mut()
                        && !net.busy.contains(&Route::Rtt)
                        && let Some(draft) = net.rtt_usb.as_mut()
                        && draft.mode.is_usb()
                        && !draft.reading_channels
                    {
                        draft.defmt = !draft.defmt;
                        cx.notify();
                    }
                }));
        let inspect = crate::ui::regular_button(Button::new("rtt-read-channels"))
            .label(w("读取通道", "Read channels"))
            .disabled(
                native
                    || busy
                    || self.scanning
                    || self.probe.is_none()
                    || invalid_speed
                    || invalid_location,
            )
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
                    .items_start()
                    .gap(px(space::MD))
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(space::FORM_GAP))
                            .child(chip)
                            .child(field(w("核编号", "Core index"), &self.core))
                            .child(speed)
                            .children(invalid_speed.then(|| {
                                text(
                                    if en { format!("Debug speed: Auto or {MIN_SPEED_KHZ}–{MAX_SPEED_KHZ} kHz") }
                                    else { format!("调试速率：Auto 或 {MIN_SPEED_KHZ}–{MAX_SPEED_KHZ} kHz") },
                                    t.danger,
                                )
                            })),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(space::FORM_GAP))
                            .child(location)
                            .child(input_column(up_label, t).child(up))
                            .child(input_column(down_label, t).child(down))
                            .child(extra),
                    ),
            )
            .child(
                line()
                    .justify_end()
                    .gap(px(space::SM))
                    .child(inspect)
                    .child(decode)
                    .child(
                        crate::ui::regular_button(Button::new("network-rtt-usb"))
                            .primary()
                            .label(w("连接 RTT", "Connect RTT"))
                            .disabled(
                                busy || self.scanning
                                    || self.probe.is_none()
                                    || invalid_speed
                                    || invalid_location
                                    || invalid_channels,
                            )
                            .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                                app.connect_network(Route::Rtt, false, cx)
                            })),
                    ),
            )
            .into_any_element()
    }
}

const SPEED_PRESETS: [(u32, &str); 9] = [
    (0, "Auto"),
    (1, "1"),
    (10, "10"),
    (50, "50"),
    (100, "100"),
    (400, "400"),
    (1000, "1000"),
    (2000, "2000"),
    (4000, "4000"),
];

fn input_column(label: &'static str, t: &Tokens) -> Div {
    col()
        .flex_1()
        .min_w_0()
        .gap(px(space::INSET))
        .child(text(label, t.ink_muted))
}

fn completion_trigger(key: &'static str, label: &'static str, disabled: bool) -> Button {
    Button::new(key)
        .ghost()
        .xsmall()
        .accessibility_label(label)
        .disabled(disabled)
        .child(Icon::new(IconId::Expand).size(px(12.)))
}

fn distinct_extra_up(mut channels: Vec<u8>, primary: Option<u8>) -> Vec<u8> {
    let mut seen = [false; 256];
    channels.retain(|&n| Some(n) != primary && !std::mem::replace(&mut seen[usize::from(n)], true));
    channels
}

fn selected_up_count(primary: Option<u8>, extra: &[u8]) -> usize {
    usize::from(primary.is_some()) + distinct_extra_up(extra.to_vec(), primary).len()
}

fn selected_up_within_budget(primary: Option<u8>, extra: &[u8]) -> bool {
    selected_up_count(primary, extra) <= MAX_SELECTED_UP
}

fn toggle_extra_up(channels: Vec<u8>, primary: Option<u8>, n: u8) -> Option<Vec<u8>> {
    if primary == Some(n) || usize::from(n) >= MAX_CATALOG_CHANNELS {
        return None;
    }
    let mut channels = distinct_extra_up(channels, primary);
    if channels.contains(&n) {
        channels.retain(|&ch| ch != n);
    } else {
        if selected_up_count(primary, &channels) >= MAX_SELECTED_UP {
            return None;
        }
        channels.push(n);
    }
    Some(channels)
}

fn same_target(a: &Config, b: &Config) -> bool {
    a.backend == b.backend
        && a.probe == b.probe
        && a.chip == b.chip
        && a.core == b.core
        && a.location == b.location
        && a.speed_khz == b.speed_khz
}

pub(super) fn short_rate_summary(rate: &RateInfo) -> String {
    match rate.maximum_khz {
        Some(max) => {
            let prefix = if rate.maximum_at_ceiling { "≥" } else { "" };
            format!("{}/{prefix}{max} kHz", rate.actual_khz)
        }
        None => format!("{} kHz", rate.actual_khz),
    }
}

fn channel_label(channel: &janus_services::rtt::ChannelInfo) -> String {
    let n = channel.number;
    let bytes = channel.capacity;
    match channel
        .name
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        Some(name) => format!("{n} · {name} · {bytes} B"),
        None => format!("{n} · {bytes} B"),
    }
}

/// The choices captured when opening a USB RTT session. A live tab must
/// never infer its active channels from the currently edited setup form.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct ChannelSelection {
    up: Vec<u8>,
    down: Option<u8>,
}

impl ChannelSelection {
    pub(super) fn from_config(config: &Config) -> Self {
        Self::new(config.up, config.additional_up.clone(), config.down)
    }

    fn new(primary: Option<u8>, additional: Vec<u8>, down: Option<u8>) -> Self {
        Self {
            up: primary
                .into_iter()
                .chain(distinct_extra_up(additional, primary))
                .collect(),
            down,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ChannelIndicator {
    number: usize,
    active: bool,
}

/// Data for the single shared footer, including the full untruncated
/// selection for assistive technology and the hover detail.
// The compact footer is a preview; the accessible/hover summary still
// contains the whole catalog. Prioritize active sparse indices when the
// directory is larger than the active-reader budget.
fn footer_preview(channels: &[ChannelIndicator]) -> Vec<&ChannelIndicator> {
    if channels.len() <= MAX_SELECTED_UP {
        return channels.iter().collect();
    }
    channels
        .iter()
        .filter(|ch| ch.active)
        .chain(channels.iter().filter(|ch| !ch.active))
        .take(MAX_SELECTED_UP)
        .collect()
}

pub(crate) struct FooterChannels {
    pub(crate) detail: Option<String>,
    up: Vec<ChannelIndicator>,
    down: Vec<ChannelIndicator>,
}

impl FooterChannels {
    fn new(catalog: &Catalog, selection: &ChannelSelection, detail: Option<String>) -> Self {
        let indicators = |channels: &[janus_services::rtt::ChannelInfo], selected: &[u8]| {
            channels
                .iter()
                .map(|c| ChannelIndicator {
                    number: c.number,
                    active: selected.iter().any(|n| usize::from(*n) == c.number),
                })
                .collect()
        };
        Self {
            detail,
            up: indicators(&catalog.up, &selection.up),
            down: indicators(&catalog.down, selection.down.as_slice()),
        }
    }

    pub(crate) fn summary(&self, en: bool) -> String {
        let describe = |name: &str, channels: &[ChannelIndicator]| {
            let numbers = |active| {
                channels
                    .iter()
                    .filter(|c| c.active == active)
                    .map(|c| c.number.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let enabled = numbers(true);
            let disabled = numbers(false);
            let show = |s: String| if s.is_empty() { "—".into() } else { s };
            format!(
                "{name}: {} {} / {} {}",
                if en { "Enabled" } else { "启用" },
                show(enabled),
                if en { "Inactive" } else { "未启用" },
                show(disabled),
            )
        };
        format!(
            "{} · {}",
            describe("Up", &self.up),
            describe("Down", &self.down)
        )
    }

    pub(crate) fn render(&self, t: Tokens, en: bool) -> AnyElement {
        let group = |name: &'static str, channels: &[ChannelIndicator]| {
            div()
                .flex()
                .items_center()
                .gap(px(space::XXS))
                .min_w_0()
                .overflow_hidden()
                .child(div().flex_shrink_0().child(name))
                .children(
                    channels
                        .is_empty()
                        .then(|| div().flex_shrink_0().child("—")),
                )
                .children(footer_preview(channels).into_iter().map(|ch| {
                    let state = if ch.active {
                        if en { "Enabled" } else { "启用" }
                    } else if en {
                        "Inactive"
                    } else {
                        "未启用"
                    };
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .min_w(px(crate::ui::design::control::INLINE_ICON))
                        .px(px(space::XXS))
                        .rounded(crate::ui::design::corner::SM)
                        .border_1()
                        .border_color(rgb(if ch.active { t.accent } else { t.line }))
                        .text_color(rgb(if ch.active { t.accent } else { t.ink_muted }))
                        .when(ch.active, |node| node.bg(rgb(t.accent_soft)))
                        .id((
                            if name == "Up" {
                                "rtt-up-indicator"
                            } else {
                                "rtt-down-indicator"
                            },
                            ch.number,
                        ))
                        .role(gpui_kit::Role::Group)
                        .aria_label(format!("{name} {}: {state}", ch.number))
                        .child(ch.number.to_string())
                }))
                .children((channels.len() > MAX_SELECTED_UP).then(|| {
                    div()
                        .flex_shrink_0()
                        .text_color(rgb(t.ink_muted))
                        .child(format!("+{}", channels.len() - MAX_SELECTED_UP))
                }))
        };
        let summary = self.summary(en);
        div()
            .id("rtt-channel-indicators")
            .flex()
            .items_center()
            .gap(px(space::SM))
            .min_w_0()
            .max_w(relative(0.65))
            .overflow_hidden()
            .aria_label(summary.clone())
            .tooltip(move |w, cx| {
                gpui_kit::component::tooltip::Tooltip::new(summary.clone()).build(w, cx)
            })
            .child(group("Up", &self.up))
            .child(group("Down", &self.down))
            .into_any_element()
    }
}

fn catalog_status(catalog: &Catalog, location: &Location, en: bool) -> String {
    let source = match location {
        Location::Auto => "Auto",
        Location::Quick if en => "Quick locate",
        Location::Quick => "快速定位",
        Location::Elf(_) => "ELF/AXF",
        Location::Address(_) if en => "Manual",
        Location::Address(_) => "手动",
    };
    format!(
        "{} · {source}: {:#X}",
        short_rate_summary(&catalog.rate),
        catalog.address
    )
}

fn parse_speed(value: &str) -> Option<u32> {
    if value.eq_ignore_ascii_case("auto") || value == "自动" {
        return Some(0);
    }
    let speed = value.parse().ok()?;
    (MIN_SPEED_KHZ..=MAX_SPEED_KHZ)
        .contains(&speed)
        .then_some(speed)
}

fn parse_extra_up(value: &str) -> Option<Vec<u8>> {
    if value.is_empty() {
        return Some(Vec::new());
    }
    let mut seen = [false; MAX_CATALOG_CHANNELS];
    let mut channels = Vec::new();
    for number in value.split(',') {
        let number: u8 = number.trim().parse().ok()?;
        let slot = seen.get_mut(usize::from(number))?;
        if !std::mem::replace(slot, true) {
            channels.push(number);
        }
    }
    Some(channels)
}

fn optional_channel(value: &str) -> Option<Option<u8>> {
    if value.is_empty() {
        Some(None)
    } else {
        value
            .parse::<u8>()
            .ok()
            .filter(|n| usize::from(*n) < MAX_CATALOG_CHANNELS)
            .map(Some)
    }
}

fn parse_location(value: &str) -> Option<Location> {
    if value.is_empty() || value.eq_ignore_ascii_case("auto") {
        return Some(Location::Auto);
    }
    if value == "快速定位" || value.eq_ignore_ascii_case("Quick locate") {
        return Some(Location::Quick);
    }
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok().map(Location::Address)
    } else {
        None
    }
}

fn probe_selection<'a, T: PartialEq>(
    selected: Option<&T>,
    mut probes: impl ExactSizeIterator<Item = &'a T>,
) -> Option<&'a T> {
    if probes.len() == 1 {
        probes.next()
    } else {
        selected.and_then(|current| probes.find(|id| *id == current))
    }
}

fn connected_channels(session: &Session) -> Option<FooterChannels> {
    if session.kind != "rtt" || !session.online {
        return None;
    }
    let link = session.network.as_ref()?;
    Some(FooterChannels::new(
        link.rtt_channels.as_ref()?,
        link.rtt_selection.as_ref()?,
        None,
    ))
}
impl JanusApp {
    /// Queue the initial enumeration after the landing view has synchronized.
    /// Repaints never enumerate directly; a pending or completed scan is not
    /// scheduled again. Leaving the page before the callback is safe.
    pub(super) fn schedule_initial_rtt_scan(&mut self, cx: &mut Cx<'_>) {
        if self.is_mock()
            || self.in_session_window()
            || self.route != Route::Rtt
            || self.devices_ui.active_tab("rtt").is_some()
        {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        if net.busy.contains(&Route::Rtt)
            || !net.rtt_usb.as_mut().is_some_and(Draft::queue_initial_scan)
        {
            return;
        }
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |app, cx| {
                let ready = app
                    .devices_ui
                    .network
                    .as_mut()
                    .and_then(|net| net.rtt_usb.as_mut())
                    .is_some_and(Draft::take_initial_scan);
                if ready && !app.in_session_window() {
                    app.scan_rtt_probes(cx);
                }
            });
        });
    }

    pub(crate) fn rtt_connected_status(&self) -> Option<FooterChannels> {
        if self.route != Route::Rtt || self.is_mock() {
            return None;
        }
        let session = self
            .devices_ui
            .active_tab("rtt")
            .and_then(|id| self.devices_ui.mock.sessions.get(&id))?;
        connected_channels(session)
    }

    pub(crate) fn rtt_setup_status(&self, cx: &App) -> Option<FooterChannels> {
        if self.route != Route::Rtt || self.is_mock() || self.devices_ui.active_tab("rtt").is_some()
        {
            return None;
        }
        let draft = self.devices_ui.network.as_ref()?.rtt_usb.as_ref()?;
        if !draft.mode.is_usb() {
            return None;
        }
        let catalog = draft.channel_catalog(cx)?;
        let location = match draft.resolved_elf(cx) {
            Some(path) => Location::Elf(path.to_owned()),
            None => parse_location(draft.location.read(cx).value().trim())?,
        };
        let selection = ChannelSelection::new(
            optional_channel(draft.up.read(cx).value().trim())?,
            parse_extra_up(draft.extra_up.read(cx).value().trim())?,
            optional_channel(draft.down.read(cx).value().trim())?,
        );
        Some(FooterChannels::new(
            catalog,
            &selection,
            Some(catalog_status(
                catalog,
                &location,
                self.language == Language::English,
            )),
        ))
    }

    pub(crate) fn set_rtt_mode(&mut self, mode: Mode, cx: &mut Cx<'_>) {
        if self.route != Route::Rtt
            || self.devices_ui.active_tab("rtt").is_some()
            || !mode.available()
        {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        if net.busy.contains(&Route::Rtt) {
            return;
        }
        let Some(draft) = net.rtt_usb.as_mut() else {
            return;
        };
        if draft.mode == mode || draft.mode_busy() {
            return;
        }
        draft.mode = mode;
        draft.catalog = None;
        draft.probe = None;
        draft.probes.clear();
        draft.scanned = false;
        draft.initial_scan_queued = false;
        draft.extra_open = false;
        net.errors.remove(&Route::Rtt);
        if mode.is_usb() {
            self.scan_rtt_probes(cx);
        }
        cx.notify();
    }

    fn pick_rtt_elf(&mut self, window: &mut Window, cx: &mut Cx<'_>) {
        if self.route != Route::Rtt || self.devices_ui.active_tab("rtt").is_some() {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        if net.busy.contains(&Route::Rtt) {
            return;
        }
        let Some(draft) = net
            .rtt_usb
            .as_mut()
            .filter(|d| d.mode.is_usb() && !d.elf.pending() && !d.reading_channels)
        else {
            return;
        };
        let field = draft.location.clone();
        draft.elf = ElfSelection::Pending;
        draft.catalog = None;
        net.errors.remove(&Route::Rtt);
        // The old address is invalid as soon as the new selection starts.
        field.update(cx, |input, cx| input.set_value("0x", window, cx));
        cx.notify();
        #[cfg(windows)]
        let picker =
            crate::pages::file_picker::pick(window, crate::pages::file_picker::Filter::Elf);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let picker = async {
            let path = rfd::AsyncFileDialog::new()
                .add_filter(
                    "ELF/AXF",
                    &[
                        "elf", "elF", "eLf", "eLF", "Elf", "ElF", "ELf", "ELF", "axf", "axF",
                        "aXf", "aXF", "Axf", "AxF", "AXf", "AXF",
                    ],
                )
                .pick_file()
                .await;
            Ok::<_, ()>(Ok::<_, ()>(path.map(|x| vec![x.path().to_path_buf()])))
        };
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(files))) => {
                    let mut files = files.into_iter();
                    match files.next().filter(|_| files.next().is_none()) {
                        Some(path) => {
                            cx.background_executor()
                                .spawn(async move { resolve_firmware(path) })
                                .await
                        }
                        None => ElfSelection::Failed,
                    }
                }
                Ok(Ok(None)) => ElfSelection::Cancelled,
                _ => ElfSelection::Failed,
            };
            let _ = this.update_in(cx, |app, window, cx| {
                let active = app.route == Route::Rtt && app.devices_ui.active_tab("rtt").is_none();
                let Some(net) = app.devices_ui.network.as_mut() else {
                    return;
                };
                let busy = net.busy.contains(&Route::Rtt);
                let Some(draft) = net
                    .rtt_usb
                    .as_mut()
                    .filter(|d| d.location == field && d.elf.pending())
                else {
                    return;
                };
                if !active || busy || !draft.mode.is_usb() || field.read(cx).value().trim() != "0x"
                {
                    draft.elf = ElfSelection::Cancelled;
                } else if let ElfSelection::Resolved { address, .. } = &result {
                    let value = address_text(*address);
                    draft.elf = result;
                    field.update(cx, |input, cx| input.set_value(value, window, cx));
                } else {
                    let failed = matches!(result, ElfSelection::Failed);
                    draft.elf = result;
                    if failed {
                        let en = app.language == Language::English;
                        let detail = if en {
                            "No valid RTT control block address found"
                        } else {
                            "未找到有效的 RTT 控制块地址"
                        };
                        use janus_core::diagnostic::{
                            Domain, Incident, Operation, Reason, Severity, report,
                        };
                        let id = report(Incident::new(
                            Domain::Rtt,
                            Operation::Inspect,
                            Reason::Invalid,
                            Severity::Warn,
                        ));
                        app.report_operation_error(
                            crate::operation_notice::NoticeScope::Window(window.window_handle()),
                            format!("{detail} [{id}]"),
                        );
                    }
                }
                cx.notify();
            });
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
        if !draft.mode.is_usb()
            || draft.mode == Mode::SeggerNative
            || draft.scanning
            || draft.reading_channels
            || draft.elf.pending()
            || net.busy.contains(&Route::Rtt)
        {
            return;
        }
        let Some(target) = draft.target(cx) else {
            net.record_error(Route::Rtt, UiNotice::RttUsbInvalid);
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
                if draft.mode.is_usb()
                    && draft
                        .target(cx)
                        .is_some_and(|current| same_target(&current, &target))
                {
                    match result {
                        Ok(catalog) => draft.catalog = Some((target, catalog)),
                        Err(error) => {
                            draft.catalog = None;
                            use janus_core::diagnostic::{Domain, Operation, report};
                            let incident = error.diagnostic(Domain::Rtt, Operation::Inspect);
                            let id = report(incident);
                            let message = format!("{error} [{id}]");
                            let notice = match incident.driver {
                                Some(driver) => UiNotice::RttDriverFailure(message, driver),
                                None => UiNotice::Raw(message),
                            };
                            net.record_error(Route::Rtt, notice);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn scan_rtt_probes(&mut self, cx: &mut Cx<'_>) {
        if self.is_mock() || self.route != Route::Rtt || self.devices_ui.active_tab("rtt").is_some()
        {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        let Some(draft) = net.rtt_usb.as_mut() else {
            return;
        };
        if !draft.mode.is_usb()
            || draft.scanning
            || draft.reading_channels
            || draft.elf.pending()
            || net.busy.contains(&Route::Rtt)
        {
            return;
        }
        let mode = draft.mode;
        let field = draft.location.clone();
        draft.scanning = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let mut probes = cx
                .background_executor()
                .spawn(async { janus_services::rtt::list_probes() })
                .await;
            if mode == Mode::SeggerNative {
                probes.retain(|p| p.id.supports_vendor_native());
            }
            let _ = this.update(cx, |app, cx| {
                let Some(draft) = app
                    .devices_ui
                    .network
                    .as_mut()
                    .and_then(|net| net.rtt_usb.as_mut())
                else {
                    return;
                };
                if draft.mode != mode || draft.location != field {
                    return;
                }
                draft.scanning = false;
                draft.scanned = true;
                let next = probe_selection(draft.probe.as_ref(), probes.iter().map(|p| &p.id));
                if draft.probe.as_ref() != next {
                    draft.catalog = None;
                }
                draft.probe = next.cloned();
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
    #[cfg(feature = "fixture-driver")]
    #[gpui_kit::test]
    fn new_rtt_draft_defaults_to_usb_direct_without_attaching(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, Context, Entity, IntoElement, Render, Window, div};
        use janus_services::{AppService, ServiceMode};

        struct Probe {
            app: Entity<JanusApp>,
        }
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.update(|cx| gpui_kit::init(cx));
        let (probe, cx) = cx.add_window_view(|window, cx| {
            let app = cx.new(|cx| {
                JanusApp::new(
                    window,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            });
            app.update(cx, |app, cx| {
                let draft = Draft::new(window, cx);
                app.devices_ui
                    .network
                    .get_or_insert_with(Default::default)
                    .rtt_usb = Some(draft);
            });
            Probe { app }
        });
        probe.update(cx, |probe, cx| {
            probe.app.update(cx, |app, cx| {
                let draft = app
                    .devices_ui
                    .network
                    .as_mut()
                    .unwrap()
                    .rtt_usb
                    .as_mut()
                    .unwrap();
                assert_eq!(
                    draft.mode,
                    Mode::Auto,
                    "a new setup must start with Auto USB"
                );
                assert!(draft.config(cx).is_none());
                assert!(!draft.scanning && !draft.scanned && !draft.reading_channels);
                assert!(draft.probe.is_none() && draft.catalog.is_none());
                assert!(draft.queue_initial_scan());
                assert!(!draft.queue_initial_scan());
                assert!(draft.take_initial_scan());
                assert!(!draft.take_initial_scan());
                // A route change before the deferred callback starts may
                // consume the queue; returning can schedule the still-unscanned draft.
                assert!(draft.queue_initial_scan());
                draft.mode = Mode::Bridge;
                assert!(!draft.take_initial_scan());
                assert!(!draft.queue_initial_scan());
                draft.mode = Mode::Auto;
                assert!(draft.queue_initial_scan());
                draft.scanning = true;
                assert!(!draft.take_initial_scan());
                assert!(!draft.queue_initial_scan());
                draft.scanning = false;
                draft.scanned = true;
                assert!(!draft.queue_initial_scan());
                draft.scanned = false;
                draft.reading_channels = true;
                assert!(!draft.queue_initial_scan());
                draft.reading_channels = false;
                // Mock setup must not queue native enumeration even with a fresh draft.
                app.goto(Route::Rtt);
                app.schedule_initial_rtt_scan(cx);
                assert!(
                    !app.devices_ui
                        .network
                        .as_ref()
                        .unwrap()
                        .rtt_usb
                        .as_ref()
                        .unwrap()
                        .initial_scan_queued
                );
            });
        });
    }
    #[test]
    fn backend_selection_is_explicit_and_native_requires_known_address() {
        assert_eq!(Mode::default(), Mode::Auto);
        assert_eq!(Mode::Auto.backend(), Some(Backend::Auto));
        assert_eq!(Mode::ProbeRs.backend(), Some(Backend::ProbeRs));
        assert_eq!(Mode::SeggerNative.backend(), Some(Backend::SeggerNative));
        assert_eq!(Mode::Bridge.backend(), None);
        assert!(!Mode::Bridge.is_usb());
        assert!(Mode::Auto.permits_target(1, &Location::Auto));
        assert!(Mode::ProbeRs.permits_target(1, &Location::Quick));
        assert!(!Mode::SeggerNative.permits_target(1, &Location::Address(0x20001100)));
        assert!(!Mode::SeggerNative.permits_target(0, &Location::Auto));
        assert!(!Mode::SeggerNative.permits_target(0, &Location::Quick));
        assert!(Mode::SeggerNative.permits_target(0, &Location::Address(0x20001100)));
        assert!(!Mode::SeggerNative.permits_target(0, &Location::Address(0)));
    }

    #[test]
    fn channel_form_layout_keeps_visible_labels_in_both_states() {
        // This checks the form's render topology; the hardware acceptance
        // exercises the corresponding visible native controls.
        let source = include_str!("live_rtt.rs")
            .split("#[cfg(test)]")
            .next()
            .unwrap();
        assert!(source.contains("input_column(up_label, t).child(up)"));
        assert!(source.contains("input_column(down_label, t).child(down)"));
    }

    #[test]
    fn connected_rtt_catalog_is_only_in_shared_footer() {
        let workspace = include_str!("pages/connect/workspace.rs");
        let shell = include_str!("shell.rs");
        assert!(!workspace.contains("summary(\"Up\", &catalog.up)"));
        assert!(shell.contains("rtt_connected_status()"));
    }

    #[test]
    fn probe_refresh_retains_current_or_selects_only_the_single_available_probe() {
        assert_eq!(probe_selection(None, [].iter()), None::<&u8>);
        assert_eq!(probe_selection(None, [1].iter()), Some(&1));
        assert_eq!(probe_selection(None, [1, 2].iter()), None);
        assert_eq!(probe_selection(Some(&2), [1, 2].iter()), Some(&2));
        assert_eq!(probe_selection(Some(&3), [1, 2].iter()), None);
        assert_eq!(probe_selection(Some(&3), [2].iter()), Some(&2));
        assert_eq!(probe_selection(Some(&3), [].iter()), None);
    }

    #[test]
    fn extra_up_selection_preserves_order_without_duplicates_or_primary() {
        assert_eq!(distinct_extra_up(vec![3, 0, 2, 3], Some(0)), vec![3, 2]);
        assert_eq!(toggle_extra_up(vec![3, 2], Some(0), 3), Some(vec![2]));
        assert_eq!(toggle_extra_up(vec![3, 2], Some(0), 7), Some(vec![3, 2, 7]));
        assert_eq!(toggle_extra_up(vec![3, 2], Some(0), 0), None);
        assert!(
            SPEED_PRESETS
                .into_iter()
                .all(|(n, label)| parse_speed(label) == Some(n))
        );
        assert_eq!(parse_speed("1234"), Some(1234));
    }

    #[test]
    fn wide_catalog_preserves_sparse_selections_and_bounds_active_preview() {
        assert_eq!(optional_channel("254"), Some(Some(254)));
        assert_eq!(optional_channel("255"), None);
        assert_eq!(parse_extra_up("254,17,254"), Some(vec![254, 17]));
        assert_eq!(parse_extra_up("1,255"), None);
        let full = (0..MAX_SELECTED_UP).map(|n| n as u8).collect::<Vec<_>>();
        assert!(selected_up_within_budget(None, &full));
        assert!(!selected_up_within_budget(Some(254), &full));
        assert_eq!(toggle_extra_up(full.clone(), None, 254), None);
        assert_eq!(
            toggle_extra_up(full, None, 1).unwrap().len(),
            MAX_SELECTED_UP - 1
        );
        let channels = (0..MAX_CATALOG_CHANNELS)
            .map(|number| ChannelIndicator {
                number,
                active: matches!(number, 17 | 254),
            })
            .collect::<Vec<_>>();
        let preview = footer_preview(&channels);
        assert_eq!(preview.len(), MAX_SELECTED_UP);
        assert_eq!((preview[0].number, preview[1].number), (17, 254));
        assert!(preview[0].active && preview[1].active);
    }

    #[test]
    fn rate_summary_shows_actual_and_max_only_when_known() {
        let mut rate = RateInfo {
            requested_khz: 0,
            actual_khz: 1000,
            maximum_khz: Some(2000),
            maximum_at_ceiling: false,
        };
        assert_eq!(short_rate_summary(&rate), "1000/2000 kHz");
        rate.maximum_khz = Some(50000);
        rate.maximum_at_ceiling = true;
        assert_eq!(short_rate_summary(&rate), "1000/≥50000 kHz");
        rate.maximum_khz = None;
        rate.maximum_at_ceiling = false;
        assert_eq!(short_rate_summary(&rate), "1000 kHz");
    }

    #[test]
    fn setup_footer_counts_dynamic_channels_without_listing_their_descriptors() {
        let mut catalog = Catalog {
            address: 0x1234,
            up: vec![janus_services::rtt::ChannelInfo {
                number: 17,
                name: Some("Example channel".into()),
                capacity: 34567,
            }],
            down: Vec::new(),
            rate: RateInfo {
                actual_khz: 1234,
                ..RateInfo::default()
            },
        };
        assert_eq!(
            catalog_status(&catalog, &Location::Quick, true),
            "1234 kHz · Quick locate: 0x1234"
        );
        assert_eq!(
            channel_label(&catalog.up[0]),
            "17 · Example channel · 34567 B"
        );
        catalog.up[0].name = None;
        assert_eq!(channel_label(&catalog.up[0]), "17 · 34567 B");
        let selection = ChannelSelection::new(Some(17), vec![29, 17], None);
        let one = FooterChannels::new(&catalog, &selection, None);
        assert_eq!(
            one.up,
            vec![ChannelIndicator {
                number: 17,
                active: true
            }]
        );
        assert!(one.down.is_empty());
        catalog.up.push(janus_services::rtt::ChannelInfo {
            number: 29,
            name: None,
            capacity: 12,
        });
        catalog.up.push(janus_services::rtt::ChannelInfo {
            number: 42,
            name: None,
            capacity: 12,
        });
        catalog.down = catalog.up.clone();
        let all = FooterChannels::new(&catalog, &selection, None);
        assert_eq!(
            all.up
                .iter()
                .filter(|c| c.active)
                .map(|c| c.number)
                .collect::<Vec<_>>(),
            vec![17, 29]
        );
        assert!(all.down.iter().all(|c| !c.active));
        assert_eq!(
            all.summary(true),
            "Up: Enabled 17, 29 / Inactive 42 · Down: Enabled — / Inactive 17, 29, 42"
        );
        let other = ChannelSelection::new(None, vec![42, 255], Some(29));
        let all = FooterChannels::new(&catalog, &other, None);
        assert_eq!(
            all.up
                .iter()
                .filter(|c| c.active)
                .map(|c| c.number)
                .collect::<Vec<_>>(),
            vec![42]
        );
        assert_eq!(
            all.down
                .iter()
                .filter(|c| c.active)
                .map(|c| c.number)
                .collect::<Vec<_>>(),
            vec![29]
        );
        assert_eq!(
            all.summary(false),
            "Up: 启用 42 / 未启用 17, 29 · Down: 启用 29 / 未启用 17, 42"
        );
        assert_eq!(
            catalog_status(&catalog, &Location::Address(0x1234), false),
            "1234 kHz · 手动: 0x1234"
        );
    }

    #[test]
    fn connected_indicators_follow_the_session_snapshot_not_the_draft() {
        let key = SessionKey {
            session_id: 77,
            epoch: 3,
        };
        let mut session = Session::new(key.session_id, "rtt", 0);
        session.online = true;
        let mut link = Link::new(key, "RTT".to_owned());
        link.rtt_bridge = true;
        session.network = Some(link);
        assert!(connected_channels(&session).is_none()); // bridge has no native catalog
        let selected = ChannelSelection::new(Some(19), vec![27], None);
        let link = session.network.as_mut().unwrap();
        let channels = vec![19, 27, 61]
            .into_iter()
            .map(|number| janus_services::rtt::ChannelInfo {
                number,
                name: None,
                capacity: 64,
            })
            .collect::<Vec<_>>();
        link.rtt_channels = Some(Catalog {
            up: channels.clone(),
            down: channels,
            ..Catalog::default()
        });
        // An enumerated catalog alone does not imply anything is enabled.
        assert!(connected_channels(&session).is_none());
        session.network.as_mut().unwrap().rtt_selection = Some(selected.clone());
        let unrelated_draft = ChannelSelection::new(Some(61), Vec::new(), Some(27));
        assert_ne!(selected, unrelated_draft);
        let status = connected_channels(&session).unwrap();
        assert_eq!(
            status
                .up
                .iter()
                .filter(|c| c.active)
                .map(|c| c.number)
                .collect::<Vec<_>>(),
            vec![19, 27]
        );
        assert!(status.down.iter().all(|c| !c.active));
        session.online = false;
        assert!(connected_channels(&session).is_none());
    }
    #[test]
    fn rtt_speed_input_defaults_to_auto_and_distinguishes_manual_rate() {
        assert_eq!(parse_speed("Auto"), Some(0));
        assert_eq!(parse_speed("自动"), Some(0));
        assert_eq!(parse_speed("1"), Some(1));
        assert_eq!(parse_speed("99"), Some(99));
        assert_eq!(parse_speed("1000"), Some(1000));
        assert_eq!(parse_speed("0"), None);
        assert_eq!(DEFAULT_SPEED_KHZ, 0);
    }

    // Minimal, valid little-endian ARM ELF32 with .bss, symbol/string and
    // section-name tables. No hardware/toolchain dependency in the fixture.
    fn firmware_fixture(symbol: &str) -> Vec<u8> {
        fn u16_at(data: &mut [u8], offset: usize, value: u16) {
            data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
        }
        fn u32_at(data: &mut [u8], offset: usize, value: u32) {
            data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        }
        let mut data = vec![0u8; 0x100 + 5 * 40];
        data[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
        u16_at(&mut data, 16, 2); // executable
        u16_at(&mut data, 18, 40); // ARM
        u32_at(&mut data, 20, 1);
        u32_at(&mut data, 32, 0x100);
        u16_at(&mut data, 40, 52);
        u16_at(&mut data, 46, 40);
        u16_at(&mut data, 48, 5);
        u16_at(&mut data, 50, 4);
        let strings = format!("\0{symbol}\0");
        data[0x60..0x60 + strings.len()].copy_from_slice(strings.as_bytes());
        let names = b"\0.bss\0.symtab\0.strtab\0.shstrtab\0";
        data[0x80..0x80 + names.len()].copy_from_slice(names);
        u32_at(&mut data, 0x50, 1); // second symbol's name
        u32_at(&mut data, 0x54, 0x2000_1100);
        u32_at(&mut data, 0x58, 24);
        data[0x5c] = 0x11; // global object
        u16_at(&mut data, 0x5e, 1); // .bss
        let mut section = |n: usize, fields: [u32; 10]| {
            for (i, field) in fields.into_iter().enumerate() {
                u32_at(&mut data, 0x100 + n * 40 + i * 4, field);
            }
        };
        section(1, [1, 8, 3, 0x2000_1100, 0, 24, 0, 0, 4, 0]);
        section(2, [6, 2, 0, 0, 0x40, 32, 3, 1, 4, 16]);
        section(3, [14, 3, 0, 0, 0x60, strings.len() as u32, 0, 0, 1, 0]);
        section(4, [22, 3, 0, 0, 0x80, names.len() as u32, 0, 0, 1, 0]);
        data
    }

    #[test]
    fn selected_elf_axf_resolves_address_without_exposing_path_and_clears_stale_source() {
        let temp = tempfile::tempdir().unwrap();
        let long = temp.path().join("firmware".repeat(10));
        std::fs::create_dir(&long).unwrap();
        for name in ["test.ElF", "test.AXF"] {
            let path = long.join(name);
            std::fs::write(&path, firmware_fixture("_SEGGER_RTT")).unwrap();
            let mut selection = resolve_firmware(path.clone());
            let shown = address_text(0x2000_1100);
            assert_eq!(shown, "0x20001100");
            assert_eq!(selection.source(&shown), Some(path.as_path()));
            assert_eq!(parse_location(&shown), Some(Location::Address(0x2000_1100)));
            assert!(parse_location(&path.to_string_lossy()).is_none());
            // Editing even to a partial address clears the previous source.
            selection.changed("0x");
            assert!(selection.source(&shown).is_none());
            selection = ElfSelection::Pending;
            assert!(selection.pending() && selection.source(&shown).is_none());
            selection = ElfSelection::Cancelled;
            assert!(selection.source(&shown).is_none());
        }
        let missing = long.join("missing.elf");
        std::fs::write(&missing, firmware_fixture("different_symbol")).unwrap();
        assert!(matches!(resolve_firmware(missing), ElfSelection::Failed));
        let invalid = long.join("invalid.axf");
        std::fs::write(&invalid, b"invalid").unwrap();
        assert!(matches!(resolve_firmware(invalid), ElfSelection::Failed));
        let wrong = long.join("wrong.txt");
        std::fs::write(&wrong, firmware_fixture("_SEGGER_RTT")).unwrap();
        assert!(matches!(resolve_firmware(wrong), ElfSelection::Failed));
    }

    #[test]
    #[ignore = "requires an explicitly selected local firmware image and expected MAP address"]
    fn actual_firmware_elf_axf_matches_expected_address() {
        let path = std::path::PathBuf::from(
            std::env::var_os("JANUS_RTT_TEST_ELF").expect("set JANUS_RTT_TEST_ELF"),
        );
        let expected = std::env::var("JANUS_RTT_TEST_ADDRESS").expect("set JANUS_RTT_TEST_ADDRESS");
        let Some(Location::Address(expected)) = parse_location(&expected) else {
            panic!("expected a hex control block address");
        };
        let resolved = resolve_firmware(path.clone());
        let ElfSelection::Resolved { address, .. } = &resolved else {
            panic!("selected local firmware did not resolve");
        };
        assert_eq!(*address, expected, "resolved address differs from MAP");
        let display = address_text(*address);
        assert_eq!(resolved.source(&display), Some(path.as_path()));
        assert_eq!(parse_location(&display), Some(Location::Address(expected)));
        println!("Resolved RTT control block address: {display}");
    }

    #[test]
    fn native_draft_parse_distinguishes_address_elf_and_disabled_channel() {
        assert!(matches!(
            parse_location("0x20000300"),
            Some(Location::Address(0x20000300))
        ));
        assert_eq!(parse_location("Auto"), Some(Location::Auto));
        assert_eq!(parse_location(""), Some(Location::Auto));
        assert_eq!(parse_location("aUtO"), Some(Location::Auto));
        assert_eq!(parse_location("快速定位"), Some(Location::Quick));
        assert_eq!(parse_location("quick LOCATE"), Some(Location::Quick));
        assert!(parse_location("0xZZ").is_none());
        assert!(parse_location("relative.elf").is_none());
        assert_eq!(optional_channel(""), Some(None));
        assert_eq!(optional_channel("2"), Some(Some(2)));
        assert_eq!(optional_channel("256"), None);
        assert_eq!(parse_extra_up("1, 3"), Some(vec![1, 3]));
        assert_eq!(parse_extra_up("1,,3"), None);
        assert_eq!(parse_speed("4000"), Some(4000));
        assert_eq!(parse_speed("400"), Some(400));
        assert_eq!(parse_speed("0"), None);
        assert_eq!(parse_speed("50001"), None);
        assert_eq!(parse_speed(""), None);
    }
}
