//! Janus main window: sidebar navigation, workspace routes and status bar.
//!
//! Pages live in [`pages`]; the shell here owns backend state (service, device
//! tabs, per-device views) and passes a borrowed [`PageContext`] to whichever
//! page renders. Backend access always goes through
//! [`janus_services::AppService`]; pages never touch transports or protocols.

mod pages;
mod theme;

rust_i18n::i18n!("../../locales", fallback = "en");

use std::{collections::HashMap, sync::mpsc, time::Duration};

use gpui_kit::{component::button::Button, *};
use janus_services::{
    AppEvent, AppService, ConnectParams, DeviceId, Direction, Error, EventFilter, Language,
    PlotSample, SerialPortInfo, ServiceMode, ThemeMode,
};
use rust_i18n::t;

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
}

/// Routes are re-exported from the page module so pages and the shell agree on
/// one enum.
pub use pages::Route;

/// Mock devices are reachable through `JANUS_BACKEND=mock`; the shipped app
/// talks to real serial ports.
fn initial_mode() -> ServiceMode {
    match std::env::var("JANUS_BACKEND").as_deref() {
        Ok("mock") => ServiceMode::Mock,
        Ok("hardware") | Err(_) => ServiceMode::Hardware,
        Ok(other) => {
            eprintln!("unknown JANUS_BACKEND={other:?}, using real serial ports");
            ServiceMode::Hardware
        }
    }
}

impl JanusApp {
    fn new(cx: &mut Context<Self>) -> Self {
        let service = AppService::with_mode(initial_mode());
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
        Self {
            service,
            events,
            devices: vec![DeviceTab {
                device_id: 0,
                port_name: active_port.clone(),
                connected: false,
            }],
            active_port,
            available_ports,
            scan_error: None,
            route: Route::Connect,
            language: Language::SimplifiedChinese,
            theme: ThemeMode::Light,
            views: HashMap::new(),
            plot_paused: false,
            last_error: None,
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
        } else {
            let device_id = self.service.connect(ConnectParams {
                port_name: port_name.clone(),
                ..ConnectParams::default()
            })?;
            if let Some(device) = self
                .devices
                .iter_mut()
                .find(|device| device.port_name == port_name)
            {
                device.device_id = device_id;
                device.connected = true;
            }
            self.views.insert(device_id, DeviceView::default());
        }
        self.last_error = None;
        Ok(())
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
            self.devices.push(DeviceTab {
                device_id: 0,
                port_name,
                connected: false,
            });
            self.last_error = None;
        }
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
        self.active_port = port;
        self.last_error = None;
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
        if let Some(view) = self.views.get_mut(&device_id) {
            view.latest_rx.clear();
            view.latest_tx.clear();
        }
    }

    /// Pauses or resumes plot ingestion without dropping buffered samples.
    pub fn toggle_plot_paused(&mut self) {
        self.plot_paused = !self.plot_paused;
    }

    /// Clears one device's plot window and bumps the generation so queued
    /// samples from before the clear are rejected.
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
                    let view = self.views.entry(device_id).or_default();
                    match direction {
                        Direction::Rx => view.latest_rx = line,
                        Direction::Tx => view.latest_tx = line,
                    }
                    changed = true;
                }
                AppEvent::PlotPoint {
                    device_id,
                    ts,
                    value,
                    generation,
                    ..
                } => {
                    let generation_current = self
                        .views
                        .get(&device_id)
                        .map(|view| view.plot_generation)
                        .unwrap_or_default();
                    if !accepts_plot_sample(self.plot_paused, generation, generation_current) {
                        continue;
                    }
                    let view = self.views.entry(device_id).or_default();
                    view.latest_plot = Some(value);
                    view.plot_points.push((ts, value));
                    if view.plot_points.len() > 200 {
                        view.plot_points.remove(0);
                    }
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

    fn context(&self) -> pages::PageContext<'_> {
        pages::PageContext {
            service: &self.service,
            active: self.active_device(),
            view: self.views.get(&self.active_device().device_id),
            available_ports: &self.available_ports,
            scan_error: self.scan_error.as_deref(),
            last_error: self.last_error.as_deref(),
            language: self.language,
            theme: self.theme,
            plot_paused: self.plot_paused,
        }
    }

    fn nav_button(
        &self,
        id: &'static str,
        label: String,
        route: Route,
        cx: &Context<Self>,
    ) -> Button {
        let active = self.route == route;
        Button::new(id)
            .label(if active {
                format!("●  {label}")
            } else {
                format!("   {label}")
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.route = route;
                cx.notify();
            }))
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

        let context = self.context();
        let content = match self.route {
            Route::Connect => pages::connect::render(&context, cx),
            Route::Terminal => pages::terminal::render(&context, cx),
            Route::Plot => pages::plot::render(&context, cx),
            Route::Tools => pages::tools::render(&context),
            Route::Settings => pages::settings::render(&context, cx),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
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
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let light = self.theme != ThemeMode::Dark;
        let ground = if light { 0xf3f3f3 } else { 0x202020 };
        let surface = if light { 0xfbfbfb } else { 0x1a1a1a };
        let ink = if light { 0x1b1b1b } else { 0xececec };
        let line = if light { 0xe0e0e0 } else { 0x383838 };
        let locale = locale_id(self.language);
        let device = self.active_device();
        let device_status = if device.connected {
            t!("device_connected", locale = locale).to_string()
        } else {
            t!("device_disconnected", locale = locale).to_string()
        };
        let language_label = match self.language {
            Language::English => t!("toggle_chinese", locale = locale).to_string(),
            Language::SimplifiedChinese => t!("toggle_english", locale = locale).to_string(),
        };
        let theme_label = match self.theme {
            ThemeMode::Dark => t!("toggle_light", locale = locale).to_string(),
            ThemeMode::System | ThemeMode::Light => t!("toggle_dark", locale = locale).to_string(),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(ground))
            .text_color(rgb(ink))
            .child(
                div()
                    .h_12()
                    .px_4()
                    .flex()
                    .items_center()
                    .justify_between()
                    .bg(rgb(surface))
                    .child(
                        div()
                            .text_lg()
                            .child(gpui_kit::component::label::Label::new(
                                t!("app_title", locale = locale).to_string(),
                            )),
                    )
                    .child(gpui_kit::component::label::Label::new(
                        t!("native_workbench", locale = locale).to_string(),
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .child(
                        div()
                            .w(px(220.))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_3()
                            .bg(rgb(surface))
                            .child(self.nav_button(
                                "nav-connect",
                                t!("connections", locale = locale).to_string(),
                                Route::Connect,
                                cx,
                            ))
                            .child(self.nav_button(
                                "nav-terminal",
                                t!("terminal", locale = locale).to_string(),
                                Route::Terminal,
                                cx,
                            ))
                            .child(self.nav_button(
                                "nav-plot",
                                t!("plot", locale = locale).to_string(),
                                Route::Plot,
                                cx,
                            ))
                            .child(self.nav_button(
                                "nav-tools",
                                t!("tools", locale = locale).to_string(),
                                Route::Tools,
                                cx,
                            ))
                            .child(self.nav_button(
                                "nav-settings",
                                t!("settings", locale = locale).to_string(),
                                Route::Settings,
                                cx,
                            )),
                    )
                    .child(div().flex_1().bg(rgb(ground)).child(self.workspace(cx))),
            )
            .child(
                div()
                    .h_9()
                    .px_3()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(rgb(line))
                    .bg(rgb(surface))
                    .child(gpui_kit::component::label::Label::new(
                        t!(
                            "device_status",
                            locale = locale,
                            device_id = device.device_id,
                            status = device_status
                        )
                        .to_string(),
                    ))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                Button::new("toggle-language")
                                    .label(language_label)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.language = match this.language {
                                            Language::English => Language::SimplifiedChinese,
                                            Language::SimplifiedChinese => Language::English,
                                        };
                                        this.service.settings_mut().set_language(this.language);
                                        cx.notify();
                                    })),
                            )
                            .child(Button::new("toggle-theme").label(theme_label).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.theme = match this.theme {
                                        ThemeMode::Dark => ThemeMode::Light,
                                        ThemeMode::System | ThemeMode::Light => ThemeMode::Dark,
                                    };
                                    this.service.settings_mut().set_theme_mode(this.theme);
                                    theme::apply(cx, this.theme);
                                    cx.notify();
                                }),
                            )),
                    ),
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

pub fn theme_name(theme: ThemeMode, locale: &str) -> String {
    match theme {
        ThemeMode::Dark => t!("theme_dark", locale = locale).to_string(),
        ThemeMode::System | ThemeMode::Light => t!("theme_light", locale = locale).to_string(),
    }
}

pub fn accepts_plot_sample(paused: bool, event_generation: u64, current_generation: u64) -> bool {
    !paused && event_generation == current_generation
}

fn main() {
    gpui_kit::application().run(|cx| {
        gpui_kit::init(cx);
        theme::init(cx);
        cx.on_window_closed(|cx, _window_id| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1024.), px(720.)),
                cx,
            ))),
            titlebar: Some(TitlebarOptions {
                title: Some("Janus".into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |_, cx| cx.new(JanusApp::new))
            .expect("failed to open the Janus window");
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::accepts_plot_sample;

    #[test]
    fn cleared_plot_generation_rejects_queued_old_samples() {
        assert!(!accepts_plot_sample(false, 0, 1));
        assert!(accepts_plot_sample(false, 1, 1));
        assert!(!accepts_plot_sample(true, 1, 1));
    }
}
