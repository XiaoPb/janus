//! Janus main window: sidebar navigation, workspace routes and status bar.
//!
//! Pages live in [`pages`]; the shell here owns backend state (service, device
//! tabs, per-device views) and passes a borrowed [`PageContext`] to whichever
//! page renders. Backend access always goes through
//! [`janus_services::AppService`]; pages never touch transports or protocols.

pub mod components;
pub mod pages;
pub mod state;
pub mod theme;
pub mod title_bar;
pub mod ui;

rust_i18n::i18n!("../../locales", fallback = "en");

use std::{
    collections::HashMap,
    sync::mpsc,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::input::{InputEvent, InputState},
    component::button::Button,
    *,
};
use janus_services::{
    AppEvent, AppService, ConnectParams, DeviceId, Direction, Error, EventFilter, Language, Parity,
    PlotSample, SerialPortInfo, ServiceMode, ThemeMode,
};
use rust_i18n::t;

use pages::plot::{PlotChannels, YRange, YRangeInputs};
use pages::terminal::{
    HistoryStep, TerminalDirection, TerminalHistory, TerminalLineBuffer, TerminalPageData,
    TerminalPayload, TerminalSendFormat, is_submit_enter,
};

pub use pages::Route;

/// One device tab shown on the connect/terminal/plot pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceTab {
    pub device_id: DeviceId,
    pub port_name: String,
    pub connected: bool,
}

/// Per-device data the UI keeps between frames.
#[derive(Default)]
pub struct DeviceView {
    pub latest_rx: String,
    pub latest_tx: String,
    pub latest_plot: Option<f64>,
    pub plot_points: Vec<(f64, f64)>,
    pub plot_generation: u64,
    pub plot_samples: u64,
    /// Per-channel plot windows keyed by channel name.
    pub channels: PlotChannels,
    pub y_range: YRange,
}

pub struct JanusApp {
    service: AppService,
    events: mpsc::Receiver<AppEvent>,
    devices: Vec<DeviceTab>,
    active_port: String,
    available_ports: Vec<SerialPortInfo>,
    scan_error: Option<String>,
    route: Route,
    language: Language,
    theme: ThemeMode,
    views: HashMap<DeviceId, DeviceView>,
    plot_paused: bool,
    last_error: Option<String>,
    /// Frame settings edited on the connect page; used for the next connect.
    serial_params: ConnectParams,
    /// Time origin for terminal line timestamps.
    terminal_clock: Instant,
    /// Bounded per-device terminal logs.
    terminal_log: HashMap<DeviceId, TerminalLineBuffer>,
    terminal_input: Entity<InputState>,
    terminal_format: TerminalSendFormat,
    terminal_auto_scroll: bool,
    terminal_history: TerminalHistory,
    terminal_history_cursor: Option<usize>,
    terminal_input_error: Option<String>,
    terminal_scroll: ScrollHandle,
    plot_y_min_input: Entity<InputState>,
    plot_y_max_input: Entity<InputState>,
    plot_y_error: Option<String>,
    /// Sidebar collapsed state
    sidebar_collapsed: bool,
}

/// A smoke launch must never fall back to the system serial adapter.
fn startup_mode(setting: Option<&str>, smoke: bool) -> Result<ServiceMode, &'static str> {
    match (setting, smoke) {
        (Some("mock"), _) | (None, false) => Ok(ServiceMode::Mock),
        (Some("hardware"), false) => Ok(ServiceMode::Hardware),
        _ => Err("Unsupported JANUS_BACKEND; --smoke-mock requires JANUS_BACKEND=mock"),
    }
}

impl JanusApp {
    fn new(window: &mut Window, cx: &mut Context<Self>, service: AppService) -> Self {
        let events = service.subscribe(EventFilter::all());
        cx.spawn(async move |this, cx| {
            loop {
                match this.update(cx, |view, cx| {
                    if view.drain_events() {
                        cx.notify();
                    }
                }) {
                    Ok(()) => {}
                    Err(_) => break,
                }
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
            }
        })
        .detach();

        let available_ports = service.scan_serial();
        let active_port = available_ports
            .first()
            .map(|port| port.port_name.clone())
            .unwrap_or_else(|| "COM1".to_owned());

        let placeholder = t!(
            "terminal_input_placeholder",
            locale = locale_id(Language::SimplifiedChinese)
        )
        .to_string();
        let terminal_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe_in(
            &terminal_input,
            window,
            |this, _input, event: &InputEvent, window, cx| {
                if is_submit_enter(event) {
                    let device_id = this.active_device().device_id;
                    this.submit_terminal_input(device_id, window, cx);
                    cx.notify();
                }
            },
        )
        .detach();

        Self {
            service,
            events,
            devices: vec![DeviceTab {
                device_id: 0,
                port_name: active_port.clone(),
                connected: false,
            }],
            active_port: active_port.clone(),
            available_ports,
            scan_error: None,
            route: Route::Connect,
            language: Language::SimplifiedChinese,
            theme: ThemeMode::Light,
            views: HashMap::new(),
            plot_paused: false,
            last_error: None,
            serial_params: ConnectParams {
                port_name: active_port,
                ..ConnectParams::default()
            },
            terminal_clock: Instant::now(),
            terminal_log: HashMap::new(),
            terminal_input,
            terminal_format: TerminalSendFormat::Text,
            terminal_auto_scroll: true,
            terminal_history: TerminalHistory::new(),
            terminal_history_cursor: None,
            terminal_input_error: None,
            terminal_scroll: ScrollHandle::default(),
            plot_y_min_input: cx.new(|cx| InputState::new(window, cx).placeholder("min")),
            plot_y_max_input: cx.new(|cx| InputState::new(window, cx).placeholder("max")),
            plot_y_error: None,
            sidebar_collapsed: false,
        }
    }

    pub fn active_device(&self) -> &DeviceTab {
        self.devices
            .iter()
            .find(|device| device.port_name == self.active_port)
            .expect("active device tab must exist")
    }

    pub fn is_mock(&self) -> bool {
        self.service.mode() == ServiceMode::Mock
    }

    /// Switches the active device tab to `port`, adding one when the port has no
    /// tab yet. Pages call this when a row in the port list is clicked.
    pub fn select_port(&mut self, port: String) {
        if !self.devices.iter().any(|device| device.port_name == port) {
            self.devices.push(DeviceTab {
                device_id: 0,
                port_name: port.clone(),
                connected: false,
            });
        }
        self.active_port = port.clone();
        self.serial_params.port_name = port;
        self.last_error = None;
    }

    pub fn toggle_active_connection(&mut self) -> Result<(), Error> {
        let (port_name, connected, device_id) = {
            let device = self.active_device();
            (device.port_name.clone(), device.connected, device.device_id)
        };
        if connected {
            self.service.disconnect(device_id)?;
            if let Some(device) = self
                .devices
                .iter_mut()
                .find(|device| device.port_name == port_name)
            {
                device.device_id = 0;
                device.connected = false;
            }
            self.views.remove(&device_id);
            self.terminal_log.remove(&device_id);
        } else {
            self.connect_port(port_name)?;
        }
        self.last_error = None;
        Ok(())
    }

    /// Serial frame settings edited on the connect page.
    pub fn serial_params(&self) -> &ConnectParams {
        &self.serial_params
    }

    pub fn set_serial_params(&mut self, params: ConnectParams) {
        self.serial_params = params;
    }

    pub fn set_baud_rate(&mut self, baud_rate: u32) {
        self.serial_params.baud_rate = baud_rate;
    }

    pub fn set_data_bits(&mut self, data_bits: u8) {
        self.serial_params.data_bits = data_bits;
    }

    pub fn set_parity(&mut self, parity: Parity) {
        self.serial_params.parity = parity;
    }

    pub fn set_stop_bits(&mut self, stop_bits: u8) {
        self.serial_params.stop_bits = stop_bits;
    }

    /// Connects `port_name` with the frame settings from the connect page.
    ///
    /// Errors are stored in `last_error` before being returned so the page can
    /// render them without another match arm.
    pub fn connect_port(&mut self, port_name: String) -> Result<(), Error> {
        let params = ConnectParams {
            port_name: port_name.clone(),
            ..self.serial_params.clone()
        };
        let result = self.service.connect(params).map(|device_id| {
            if let Some(device) = self
                .devices
                .iter_mut()
                .find(|device| device.port_name == port_name)
            {
                device.device_id = device_id;
                device.connected = true;
            } else {
                self.devices.push(DeviceTab {
                    device_id,
                    port_name: port_name.clone(),
                    connected: true,
                });
            }
            self.views.insert(device_id, DeviceView::default());
        });
        match &result {
            Ok(()) => self.last_error = None,
            Err(error) => self.last_error = Some(error.to_string()),
        }
        result
    }

    /// Whether some device tab currently owns `port_name`.
    pub fn is_port_connected(&self, port_name: &str) -> bool {
        self.devices
            .iter()
            .any(|device| device.connected && device.port_name == port_name)
    }

    /// Ports that currently own a connected device tab.
    pub fn connected_ports(&self) -> Vec<String> {
        self.devices
            .iter()
            .filter(|device| device.connected)
            .map(|device| device.port_name.clone())
            .collect()
    }

    /// Frame settings that apply to the active device.
    pub fn active_connect_params(&self) -> ConnectParams {
        let active = self.active_device();
        ConnectParams {
            port_name: active.port_name.clone(),
            ..self.serial_params.clone()
        }
    }

    /// Re-enumerates ports and drops tabs whose port disappeared.
    pub fn rescan_ports(&mut self) {
        match self.service.scan_serial_checked() {
            Ok(ports) => {
                self.available_ports = ports;
                self.scan_error = None;
            }
            Err(error) => {
                self.available_ports.clear();
                self.scan_error = Some(error.to_string());
            }
        }
        let available = self.available_ports.clone();
        self.devices.retain(|device| {
            device.connected
                || available
                    .iter()
                    .any(|port| port.port_name == device.port_name)
        });
        if self.devices.is_empty()
            && let Some(port) = self.available_ports.first()
        {
            self.devices.push(DeviceTab {
                device_id: 0,
                port_name: port.port_name.clone(),
                connected: false,
            });
        }
        if !self
            .devices
            .iter()
            .any(|device| device.port_name == self.active_port)
            && let Some(device) = self.devices.first()
        {
            self.active_port = device.port_name.clone();
            self.serial_params.port_name = device.port_name.clone();
        }
    }

    /// Adds a device tab for an enumerable port that has no tab yet.
    fn add_device_tab(&mut self) {
        if let Some(port) = self.available_ports.iter().find(|port| {
            !self
                .devices
                .iter()
                .any(|device| device.port_name == port.port_name)
        }) {
            let port_name = port.port_name.clone();
            self.active_port = port_name.clone();
            self.serial_params.port_name = port_name.clone();
            self.devices.push(DeviceTab {
                device_id: 0,
                port_name,
                connected: false,
            });
            self.last_error = None;
        }
    }

    /// Clears one device's terminal log, keeping its byte counters reset too.
    pub fn clear_terminal_log(&mut self, device_id: DeviceId) {
        self.terminal_log.entry(device_id).or_default().clear();
        self.terminal_input_error = None;
    }

    pub fn toggle_terminal_auto_scroll(&mut self) {
        self.terminal_auto_scroll = !self.terminal_auto_scroll;
        if self.terminal_auto_scroll {
            self.terminal_scroll.scroll_to_bottom();
        }
    }

    pub fn set_terminal_auto_scroll(&mut self, on: bool) {
        self.terminal_auto_scroll = on;
        if on {
            self.terminal_scroll.scroll_to_bottom();
        }
    }

    pub fn scroll_terminal_to_bottom(&mut self) {
        self.terminal_scroll.scroll_to_bottom();
    }

    pub fn toggle_terminal_format(&mut self) {
        self.terminal_format = self.terminal_format.toggle();
        self.terminal_input_error = None;
    }

    /// Parses the terminal input and sends it to `device_id`.
    ///
    /// Invalid HEX stays in the input so the operator can fix it; a successful
    /// send records history and clears the field.
    pub fn submit_terminal_input(
        &mut self,
        device_id: DeviceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let raw = self.terminal_input.read(cx).value().to_string();
        let locale = locale_id(self.language);
        match pages::terminal::parse_payload(&raw, self.terminal_format) {
            TerminalPayload::Empty => {
                self.terminal_input_error = None;
            }
            TerminalPayload::InvalidHex(error) => {
                self.terminal_input_error = Some(error.message(locale));
                self.terminal_history_cursor = None;
            }
            TerminalPayload::Ready(bytes) => match self.service.send(device_id, &bytes) {
                Ok(()) => {
                    self.terminal_input_error = None;
                    self.terminal_history.record(raw);
                    self.terminal_history_cursor = None;
                    self.terminal_input.update(cx, |input, cx| {
                        input.set_value("", window, cx);
                    });
                }
                Err(error) => {
                    self.terminal_input_error = Some(
                        t!("send_failed", locale = locale, message = error.to_string()).to_string(),
                    );
                }
            },
        }
    }

    /// Moves through the send history with the arrow keys.
    pub fn recall_terminal_history(
        &mut self,
        step: HistoryStep,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.terminal_input.read(cx).value().to_string();
        let (cursor, text) =
            self.terminal_history
                .navigate(self.terminal_history_cursor, step, &draft);
        self.terminal_history_cursor = cursor;
        self.terminal_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
        });
    }

    /// Sends one line of text to a connected device, appending a newline.
    pub fn send_line(&mut self, device_id: DeviceId, text: &str) -> Result<(), Error> {
        let mut bytes = text.as_bytes().to_vec();
        if !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        self.service.send(device_id, &bytes)
    }

    pub fn clear_terminal(&mut self, device_id: DeviceId) {
        self.clear_terminal_log(device_id);
    }

    pub fn toggle_plot_paused(&mut self) {
        self.plot_paused = !self.plot_paused;
    }

    /// Clears one device's plot window and bumps the generation so queued
    pub fn clear_plot(&mut self, device_id: DeviceId) {
        let generation = self.service.clear_plot(device_id).unwrap_or_else(|_| {
            self.views
                .get(&device_id)
                .map(|view| view.plot_generation)
                .unwrap_or_default()
                + 1
        });
        let view = self.views.entry(device_id).or_default();
        view.plot_generation = generation;
        view.plot_samples = 0;
        view.latest_plot = None;
        view.plot_points.clear();
        view.channels.clear();
    }

    pub fn toggle_plot_channel(&mut self, device_id: DeviceId, channel: &str) {
        if let Some(view) = self.views.get_mut(&device_id) {
            view.channels.toggle_channel(channel);
        }
    }

    /// Shows every channel, or hides them all when any channel is hidden.
    pub fn toggle_all_plot_channels(&mut self, device_id: DeviceId) {
        if let Some(view) = self.views.get_mut(&device_id) {
            view.channels.toggle_all();
        }
    }

    /// Explicitly shows or hides every channel, used by the legend buttons.
    pub fn set_all_plot_channels(&mut self, device_id: DeviceId, visible: bool) {
        if let Some(view) = self.views.get_mut(&device_id) {
            view.channels.set_all_visible(visible);
        }
    }

    pub fn set_plot_y_range(&mut self, device_id: DeviceId, range: YRange) {
        let view = self.views.entry(device_id).or_default();
        view.y_range = range;
    }

    /// Reads the Y-axis min/max inputs and applies them as a fixed range.
    ///
    /// Invalid text keeps the previous range and surfaces a message instead of
    /// silently clamping to something the operator did not type.
    pub fn apply_plot_y_inputs(
        &mut self,
        device_id: DeviceId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let min = self.plot_y_min_input.read(cx).value().to_string();
        let max = self.plot_y_max_input.read(cx).value().to_string();
        let locale = locale_id(self.language);
        match YRange::parse(&min, &max) {
            Some(range) => {
                self.set_plot_y_range(device_id, range);
                self.plot_y_error = None;
                cx.notify();
            }
            None => {
                self.plot_y_error = Some(t!("plot_y_invalid", locale = locale).to_string());
                cx.notify();
            }
        }
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        self.theme = mode;
        let settings = self.service.settings_mut();
        settings.set_theme_mode(mode);
        settings.save();
        theme::apply(cx, mode);
        cx.notify();
    }

    pub fn set_language_choice(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        let settings = self.service.settings_mut();
        settings.set_language(language);
        settings.save();
        cx.notify();
    }

    pub fn set_last_error(&mut self, error: impl Into<String>) {
        self.last_error = Some(error.into());
    }

    pub fn goto(&mut self, route: Route) {
        self.route = route;
    }

    pub fn adjust_font_size(&mut self, delta: i16) {
        let current = i16::from(self.service.settings().font_size());
        let next = current.saturating_add(delta).clamp(10, 24) as u8;
        let settings = self.service.settings_mut();
        settings.set_font_size(next);
        settings.save();
    }

    pub fn reset_data_path(&mut self) {
        let settings = self.service.settings_mut();
        settings.set_data_path("Documents/Janus".to_owned());
        settings.save();
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_collapsed = !self.sidebar_collapsed;
        cx.notify();
    }

    fn drain_events(&mut self) -> bool {
        // Real serial connections only surface data when the service is pumped;
        // mock connections publish from their own thread and ignore this.
        self.service.pump();
        let mut changed = false;
        for event in self.events.try_iter() {
            match event {
                AppEvent::Connected { device_id, .. } => {
                    if let Some(device) = self
                        .devices
                        .iter_mut()
                        .find(|device| device.device_id == device_id)
                    {
                        device.connected = true;
                    }
                    changed = true;
                }
                AppEvent::Disconnected { device_id, reason } => {
                    if let Some(device) = self
                        .devices
                        .iter_mut()
                        .find(|device| device.device_id == device_id)
                    {
                        device.device_id = 0;
                        device.connected = false;
                    }
                    self.views.remove(&device_id);
                    self.terminal_log.remove(&device_id);
                    self.last_error = Some(reason);
                    changed = true;
                }
                AppEvent::Error { device_id, error } => {
                    if self
                        .devices
                        .iter()
                        .any(|device| device.device_id == device_id)
                    {
                        self.last_error = Some(error.to_string());
                        changed = true;
                    }
                }
                AppEvent::TextLine {
                    device_id,
                    direction,
                    line,
                } => {
                    let timestamp_ms = self.terminal_clock.elapsed().as_millis() as u64;
                    {
                        let view = self.views.entry(device_id).or_default();
                        match direction {
                            Direction::Rx => view.latest_rx = line.clone(),
                            Direction::Tx => view.latest_tx = line.clone(),
                        }
                    }
                    self.terminal_log.entry(device_id).or_default().push(
                        timestamp_ms,
                        TerminalDirection::from_direction(direction),
                        line,
                    );
                    if self.terminal_auto_scroll {
                        self.terminal_scroll.scroll_to_bottom();
                    }
                    changed = true;
                }
                AppEvent::PlotPoint {
                    device_id,
                    channel,
                    ts,
                    value,
                    generation,
                } => {
                    let generation_current = self
                        .views
                        .get(&device_id)
                        .map(|view| view.plot_generation)
                        .unwrap_or_default();
                    if !accepts_plot_sample(self.plot_paused, generation, generation_current) {
                        continue;
                    }
                    let capacity = self
                        .service
                        .pipeline()
                        .capacity()
                        .min(pages::plot::PLOT_WINDOW_CAPACITY);
                    let view = self.views.entry(device_id).or_default();
                    view.channels.ingest(&channel, ts, value, capacity);
                    view.latest_plot = Some(value);
                    view.plot_samples += 1;
                    // The bounded pipeline is the long-running store; the UI
                    // window above stays small so the chart scale is stable.
                    self.service
                        .push_plot_sample(&format!("device-{device_id}"), PlotSample { ts, value });
                    changed = true;
                }
                AppEvent::Status { .. } | AppEvent::FrameReceived { .. } => {}
            }
        }
        changed
    }

    /// Runs `f` with a page context that borrows `connected_ports`.
    ///
    /// `PageContext` only borrows for the duration of the call, so this keeps
    /// the derived port list alive exactly as long as the render needs it.
    fn with_page_context<R>(&self, f: impl FnOnce(&pages::PageContext<'_>) -> R) -> R {
        let connected_ports = self.connected_ports();
        let context = pages::PageContext {
            service: &self.service,
            active: self.active_device(),
            view: self.views.get(&self.active_device().device_id),
            available_ports: &self.available_ports,
            scan_error: self.scan_error.as_deref(),
            last_error: self.last_error.as_deref(),
            language: self.language,
            theme: self.theme,
            plot_paused: self.plot_paused,
            serial_params: &self.serial_params,
            connected_ports: &connected_ports,
        };
        f(&context)
    }

    fn workspace(&self, cx: &mut Context<Self>) -> AnyElement {
        let locale = locale_id(self.language);
        let mut tabs = div().flex().gap_2();
        if matches!(self.route, Route::Connect | Route::Terminal | Route::Plot) {
            for device in &self.devices {
                let port = device.port_name.clone();
                let label = if port == self.active_port {
                    format!("● {port}")
                } else {
                    port.clone()
                };
                tabs = tabs.child(
                    Button::new(format!("device-tab-{port}"))
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.active_port = port.clone();
                            cx.notify();
                        })),
                );
            }
            let can_add_tab = self.available_ports.iter().any(|port| {
                !self
                    .devices
                    .iter()
                    .any(|device| device.port_name == port.port_name)
            });
            if self.route == Route::Connect && can_add_tab {
                tabs = tabs.child(
                    Button::new("add-device")
                        .label(t!("add_device", locale = locale).to_string())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.add_device_tab();
                            cx.notify();
                        })),
                );
            }
        }

        let content = if self.route == Route::Terminal {
            let device_id = self.active_device().device_id;
            let terminal = TerminalPageData {
                log: self.terminal_log.get(&device_id),
                input: Some(&self.terminal_input),
                format: self.terminal_format,
                auto_scroll: self.terminal_auto_scroll,
                history: Some(&self.terminal_history),
                input_error: self.terminal_input_error.as_deref(),
                scroll: Some(&self.terminal_scroll.clone()),
            };
            self.with_page_context(|context| pages::terminal::render(context, &terminal, cx))
        } else {
            let y_inputs = YRangeInputs {
                min: Some(&self.plot_y_min_input),
                max: Some(&self.plot_y_max_input),
                error: self.plot_y_error.as_deref(),
            };
            self.with_page_context(|context| match self.route {
                Route::Connect => pages::connect::render(context, cx),
                Route::Terminal => unreachable!("terminal handled above"),
                Route::Plot => pages::plot::render(context, &y_inputs, cx),
                Route::Tools => pages::tools::render(context),
                Route::Settings => pages::settings::render(context, cx),
            })
        };

        let body_size = self.service.settings().font_size();
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .text_size(px(f32::from(body_size)))
            .child(
                div()
                    .text_2xl()
                    .child(gpui_kit::component::label::Label::new(
                        self.route.title(self.language),
                    )),
            )
            .child(tabs)
            .child(div().flex().flex_col().gap_3().child(content))
            .into_any_element()
    }
}

impl Render for JanusApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tokens = ui::Tokens::for_theme(self.theme);
        let locale = locale_id(self.language);
        let device = self.active_device();
        let device_status = if device.connected {
            t!("device_connected", locale = locale).to_string()
        } else {
            t!("device_disconnected", locale = locale).to_string()
        };

        // New TitleBar state
        let title_bar_state =
            components::title_bar::TitleBarState::from_window(window, self.sidebar_collapsed);

        // Render new TitleBar Row 1
        let title_bar = components::title_bar::render(
            &tokens,
            &title_bar_state,
            self.language,
            &components::title_bar::LocaleStrings {
                title_bar_minimize: t!("title_bar_minimize", locale = locale).to_string(),
                title_bar_maximize: t!("title_bar_maximize", locale = locale).to_string(),
                title_bar_restore: t!("title_bar_restore", locale = locale).to_string(),
                title_bar_close: t!("title_bar_close", locale = locale).to_string(),
            },
            cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)),
        );

        // Sidebar width
        let sidebar_width = title_bar_state.sidebar_width();

        // Render new Sidebar
        let sidebar = components::sidebar::render(
            &tokens,
            sidebar_width,
            self.sidebar_collapsed,
            self.route,
            &components::sidebar::SidebarPage::PAGES
                .iter()
                .map(|p| (p.label_key, p.route.title(self.language)))
                .collect::<Vec<_>>(),
            cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)),
            |route| {
                Box::new(cx.listener(move |this, _, _, cx| {
                    this.goto(route);
                    cx.notify();
                }))
            },
        );

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(tokens.background))
            .text_color(rgb(tokens.ink))
            .child(title_bar)
            .child(
                div().flex_1().flex().child(sidebar).child(
                    div()
                        .flex_1()
                        .bg(rgb(tokens.background))
                        .child(self.workspace(cx)),
                ),
            )
            .child(
                div()
                    .h_9()
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(rgb(tokens.line))
                    .bg(rgb(tokens.surface))
                    .child(gpui_kit::component::label::Label::new(
                        t!(
                            "device_status",
                            locale = locale,
                            device_id = device.device_id,
                            status = device_status
                        )
                        .to_string(),
                    )),
            )
    }
}

pub fn locale_id(language: Language) -> &'static str {
    match language {
        Language::English => "en",
        Language::SimplifiedChinese => "zh-CN",
    }
}

pub fn language_name(language: Language) -> String {
    let locale = locale_id(language);
    match language {
        Language::English => t!("language_english", locale = locale).to_string(),
        Language::SimplifiedChinese => t!("language_chinese", locale = locale).to_string(),
    }
}

/// Short language label for the settings page selectors.
pub fn language_label(language: Language) -> String {
    match language {
        Language::English => "English".to_owned(),
        Language::SimplifiedChinese => language_name(Language::SimplifiedChinese),
    }
}

pub fn theme_name(theme: ThemeMode, locale: &str) -> String {
    match theme {
        ThemeMode::Dark => t!("theme_dark", locale = locale).to_string(),
        ThemeMode::System | ThemeMode::Light => t!("theme_light", locale = locale).to_string(),
    }
}

pub fn accepts_plot_sample(paused: bool, event_generation: u64, current_generation: u64) -> bool {
    !paused && event_generation == current_generation
}

pub fn run() {
    let smoke = std::env::args().any(|arg| arg == "--smoke-mock");
    let mode =
        startup_mode(std::env::var("JANUS_BACKEND").ok().as_deref(), smoke).unwrap_or_else(|err| {
            eprintln!("{err}");
            std::process::exit(2)
        });
    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            cx.on_window_closed(|cx, _window_id| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            // The app draws its own title bar: the window keeps a transparent
            // client-side decoration so dragging, resizing and the window controls
            // stay native, while the look is fully ours.
            let options = WindowOptions {
                show: !smoke,
                focus: !smoke,
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1024.), px(720.)),
                    cx,
                ))),
                window_min_size: Some(size(px(880.), px(560.))),
                titlebar: Some(TitlebarOptions {
                    title: None,
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                app_owns_titlebar_drag: false,
                ..Default::default()
            };
            let opening = gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| JanusApp::new(window, cx, AppService::with_mode(mode)))
            });
            cx.spawn(async move |cx| {
                let (_, app) = opening.await.expect("failed to open the Janus window");
                if smoke {
                    cx.update(|cx| {
                        assert!(app.read(cx).is_mock());
                        eprintln!("JANUS_SMOKE_OK mock window initialized (hidden)");
                        cx.quit();
                    });
                }
            })
            .detach();
            if !smoke {
                cx.activate(true);
            }
        });
}

#[cfg(test)]
pub mod tests {
    use super::{ServiceMode, accepts_plot_sample, startup_mode};
    #[test]
    fn smoke_requires_explicit_mock() {
        assert_eq!(startup_mode(Some("mock"), true), Ok(ServiceMode::Mock));
        assert!(startup_mode(Some("hardware"), true).is_err());
        assert!(startup_mode(None, true).is_err());
        assert!(startup_mode(Some("unknown"), false).is_err());
        assert_eq!(startup_mode(None, false), Ok(ServiceMode::Mock));
    }

    #[test]
    fn cleared_plot_generation_rejects_queued_old_samples() {
        assert!(!accepts_plot_sample(false, 0, 1));
        assert!(accepts_plot_sample(false, 1, 1));
        assert!(!accepts_plot_sample(true, 1, 1));
    }
}
