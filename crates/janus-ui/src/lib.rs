//! Janus main window: sidebar navigation, workspace routes and status bar.
//!
//! Pages live in [`pages`]; the shell here owns backend state (service, device
//! tabs, per-device views) and passes a borrowed [`PageContext`] to whichever
//! page renders. Backend access always goes through
//! [`janus_services::AppService`]; pages never touch transports or protocols.

pub mod components;

mod live_uart;
#[cfg(all(windows, feature = "mcp-local-dev"))]
mod mcp_desktop;
#[cfg(all(windows, feature = "mcp-local-dev"))]
mod mcp_factory;
#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
mod mcp_live;
pub mod pages;
mod platform_paths;
mod plot_smoke;
mod privacy;
mod remote_modbus_write;
mod runtime_log;
pub mod state;
pub mod theme;
pub mod title_bar;
pub mod ui;
#[cfg(windows)]
mod update_install;
mod windows_delivery;

rust_i18n::i18n!("../../locales", fallback = "en");

use std::{
    collections::HashMap,
    sync::mpsc,
    time::{Duration, Instant},
};

use gpui_kit::{
    base::input::{InputEvent, InputState},
    *,
};
use janus_services::{
    AppEvent, AppService, ConnectParams, DeviceId, Direction, Error, EventFilter, Language, Parity,
    PlotSample, SerialPortInfo, ServiceMode, ThemeMode,
};
use rust_i18n::t;

use pages::plot::{PlotChannels, YRange};
use pages::terminal::{
    HistoryStep, TerminalDirection, TerminalHistory, TerminalLineBuffer, TerminalPayload,
    TerminalSendFormat, is_submit_enter,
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

mod event_budget;
mod help;
mod session_windows;
#[cfg(all(test, feature = "fixture-driver"))]
mod throughput_fixture;

fn unchanged_frozen_windows<T: Ord + Copy, S: PartialEq>(
    before: &std::collections::BTreeMap<T, S>,
    after: &std::collections::BTreeMap<T, S>,
) -> Vec<T> {
    before
        .iter()
        .filter_map(|(id, stamp)| (after.get(id) == Some(stamp)).then_some(*id))
        .collect()
}

enum EventRefresh {
    None,
    General,
    SamplesExcept(Vec<gpui_kit::WindowId>),
}

impl EventRefresh {
    fn publish(self, cx: &mut Context<JanusApp>) {
        match self {
            Self::None => {}
            Self::General => cx.notify(),
            Self::SamplesExcept(frozen) => {
                // The owner is a render dependency of every detached plot. An owner
                // notification would dirty all of them, even without their observers.
                let owner = cx.entity_id();
                cx.defer(move |cx| {
                    for handle in cx.windows() {
                        if frozen.binary_search(&handle.window_id()).is_ok() {
                            continue;
                        }
                        let _ = handle.update(cx, |root, window, cx| {
                            // GPUI Kit wraps each application's content in a
                            // distinct base::Root. Notify the actual window's
                            // wrapper, not the shared content/state entity.
                            if root.entity_id() == owner {
                                // Also support an unwrapped primary without
                                // notifying a dependency of the frozen child.
                                window.refresh();
                            } else {
                                cx.notify(root.entity_id());
                            }
                        });
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod sample_refresh_tests {
    use super::unchanged_frozen_windows;

    #[test]
    fn sample_refresh_skips_only_the_same_unchanged_frozen_window() {
        use std::collections::BTreeMap;
        let before = BTreeMap::from([(1, (42, 0)), (2, (43, 0)), (3, (44, 0)), (4, (45, 0))]);
        let after = BTreeMap::from([(1, (42, 0)), (2, (43, 1)), (4, (46, 0)), (5, (48, 0))]);
        assert_eq!(unchanged_frozen_windows(&before, &after), vec![1]);
    }
}

pub struct JanusApp {
    help_window: help::HelpWindow,
    session_windows: session_windows::Dock,
    service: AppService,

    events: mpsc::Receiver<AppEvent>,
    /// FIFO work may outlive a single L0 wake. This one-slot wake carries no
    /// event data; the reliable EventBus remains the sole source of events.
    event_continue: flume::Sender<()>,
    event_drain_pending: bool,
    event_dispatch_deferred: bool,
    event_fairness: event_budget::DeferredFairness,
    event_fair_cursor: Option<janus_services::SessionKey>,
    event_refresh: event_budget::RefreshGate,
    runtime_log_failed: bool,
    session_log: runtime_log::SessionEvents,
    devices: Vec<DeviceTab>,
    live_tab: Option<DeviceId>,
    live_wire: (u64, u64),
    live_editor: Option<DeviceId>,
    live_drafts: HashMap<DeviceId, live_uart::Draft>,
    live_configs: HashMap<DeviceId, ConnectParams>,
    active_port: String,
    available_ports: Vec<SerialPortInfo>,
    scan_error: Option<String>,
    route: Route,
    language: Language,
    theme: ThemeMode,
    system_theme: ThemeMode,
    kit_style: Option<(
        ThemeMode,
        ui::Tokens,
        u8,
        String,
        theme::glass::ControlSurfaces,
    )>,
    views: HashMap<DeviceId, DeviceView>,
    plot_paused: bool,
    last_error: Option<String>,
    operation_notices: operation_notice::NoticeQueue,
    remote_modbus_pending: (Option<u64>, usize),
    /// Frame settings edited on the connect page; used for the next connect.
    serial_params: ConnectParams,
    /// Time origin for terminal line timestamps.
    terminal_clock: Instant,
    status_second: u64,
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
    layout_probe: Option<state::layout::LayoutProbe>,
    material_report_pending: bool,
    rail: state::navigation::Rail,
    input: state::shell_input::ShellInput,
    preferences: pages::settings::Preferences,
    #[cfg(windows)]
    mcp_window: mcp_window::State,
    toolbox: pages::tools::Toolbox,
    devices_ui: pages::connect::DeviceWorkspace,
    protocol_panel: pages::protocols::ProtocolPanel,
    dashboard: pages::dashboard::Workspace,
    plot_workspace: pages::plot::PlotWorkspace,
    searching: bool,
    search: Entity<InputState>,
}

impl JanusApp {
    fn guard_factory_close(
        &self,
        window: &mut gpui_kit::Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> bool {
        if !self.service.factory_busy() {
            return false;
        }
        let en = self.language == Language::English;
        let prompt = window.prompt(
            crate::gpui::PromptLevel::Info,
            if en {
                "Cancel the factory test and wait for cleanup before closing"
            } else {
                "请先取消产测并等待清理完成"
            },
            None,
            &[if en { "OK" } else { "确定" }],
            cx,
        );
        cx.spawn(async move |_, _| {
            let _ = prompt.await;
        })
        .detach();
        true
    }
}

fn is_isolated_fixture(mode: ServiceMode, fixture: bool) -> bool {
    fixture && mode == ServiceMode::Mock
}

/// Normal launches always use real transports. Explicit fixture launches
/// must never fall back to the system serial adapter.
fn startup_mode(setting: Option<&str>, fixture: bool) -> Result<ServiceMode, &'static str> {
    match (fixture, setting) {
        (false, _) => Ok(ServiceMode::Hardware),
        (true, Some("mock")) => Ok(ServiceMode::Mock),
        (true, _) => Err("Explicit test fixtures require JANUS_BACKEND=mock."),
    }
}

impl JanusApp {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        mut service: AppService,
        #[allow(unused_mut)] mut preferences: pages::settings::Preferences,
    ) -> Self {
        Self::register_plot_windows(window, cx);
        Self::register_session_windows(window, cx);
        let offline = service.mode() == ServiceMode::Mock;
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        {
            preferences
                .mcp_local
                .enable(!offline && mcp_desktop::requested(std::env::args_os()));
            if preferences.mcp_local.enabled() {
                cx.observe_window_activation(window, |app, window, cx| {
                    if !window.is_window_active() {
                        app.preferences.mcp_local.hide();
                        cx.notify();
                    }
                })
                .detach();
            }
        }
        // Window manager interruptions may not deliver a final mouse event
        // to the shell (including a native resize during a held drag).
        cx.observe_window_activation(window, |app, window, cx| {
            if !window.is_window_active() {
                app.rail.end_resize();
                if app.dashboard.cancel_drag() {
                    cx.notify()
                }
            }
        })
        .detach();
        cx.observe_window_bounds(window, |app, _, cx| {
            app.rail.end_resize();
            if app.dashboard.cancel_drag() {
                cx.notify()
            }
        })
        .detach();
        preferences.restore_artwork(cx);
        let startup = preferences.applied();
        let automation_root = startup.storage_root();
        runtime_log::emit(runtime_log::Event::WindowReady);
        let requested_theme = startup.theme_mode();
        let system_theme = theme_for_appearance(window.appearance());
        let theme = resolve_theme(requested_theme, system_theme);
        cx.observe_window_appearance(window, |this, window, cx| {
            this.system_theme = theme_for_appearance(window.appearance());
            this.refresh_effective_theme(cx);
        })
        .detach();
        let language = startup.language();
        let settings = service.settings_mut();
        settings.set_theme_mode(requested_theme);
        settings.set_language(language);
        settings.set_font_size(startup.size);
        if let Some(root) = startup.storage_root() {
            settings.set_data_path(root.join("data").to_string_lossy().into_owned());
        }
        theme::legacy::apply_resolved(
            cx,
            theme,
            startup.appearance_tokens(ui::Tokens::for_theme(theme)),
            startup.size,
        );
        let search = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(
            &search,
            window,
            |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Focus)
                    && !this.searching
                    && input.read(cx).focus_handle(cx).is_focused(window)
                {
                    this.toggle_search(window, cx);
                }
                if !this.searching {
                    return;
                }
                if matches!(event, InputEvent::Change) {
                    this.reset_search_cursor();
                } else if is_submit_enter(event) && !input.read(cx).is_composing() {
                    // Alternate/native submit paths can emit PressEnter
                    // without dispatching the keyboard Enter action.
                    this.confirm_search(window, cx);
                }
                cx.notify();
            },
        )
        .detach();
        let text = cx.text_system().clone();
        cx.spawn(async move |this, cx| {
            let names = cx
                .background_executor()
                .spawn(async move {
                    let mut names = text.all_font_names();
                    names.retain(|s| {
                        !s.starts_with(['@', '.'])
                            && !s.trim().is_empty()
                            && !s.chars().any(char::is_control)
                    });
                    names.sort();
                    names.dedup();
                    names
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.preferences.interface_fonts = names;
                cx.notify();
            });
        })
        .detach();
        let events = service.subscribe(EventFilter::all());
        // L0 readiness and UI FIFO continuation are independent. A bounded
        // wake can be coalesced, but the reliable events themselves are never
        // discarded. Mock also has a consumer for an existing GUI backlog.
        let ready = service.wakeups();
        let (event_continue, continuation) = flume::bounded::<()>(1);
        cx.spawn(async move |this, cx| {
            use std::{
                future::{Future, poll_fn},
                pin::pin,
                task::Poll,
            };
            let mut refresh_deadline: Option<Instant> = None;
            loop {
                // A sample can be the last event in the queue. Present it at
                // its fixed deadline even if no further L0 wake arrives.
                let clock = cx.background_executor();
                let mut sample_timer = refresh_deadline.map(|deadline| {
                    Box::pin(clock.timer(deadline.saturating_duration_since(clock.now())))
                });
                let mut l0 = pin!(ready.recv_async());
                let mut ui = pin!(continuation.recv_async());
                let (signal, l0_ready) = poll_fn(|cx| {
                    // ACK readiness can be latency-sensitive even when UI
                    // continuation is already signalled. Every wake still
                    // drains one GUI FIFO slice, so UI cannot be starved.
                    if !offline && let Poll::Ready(signal) = l0.as_mut().poll(cx) {
                        return Poll::Ready((signal.is_ok(), true));
                    }
                    if let Poll::Ready(signal) = ui.as_mut().poll(cx) {
                        return Poll::Ready((signal.is_ok(), false));
                    }
                    if let Some(timer) = &mut sample_timer
                        && timer.as_mut().poll(cx).is_ready()
                    {
                        return Poll::Ready((true, false));
                    }
                    Poll::Pending
                })
                .await;
                if !signal {
                    break;
                }
                let Ok(deadline) = this.update(cx, |view, cx| {
                    let started = Instant::now();
                    if l0_ready {
                        view.dispatch_ui_timer_ready();
                    } else {
                        view.dispatch_ui_ready();
                    }
                    view.drain_event_slice(started, cx.background_executor().now())
                        .publish(cx);
                    view.event_refresh
                        .next_deadline()
                        .into_iter()
                        .chain(view.dashboard.acquisition_deadline())
                        .chain(
                            (view.route == Route::Dashboard)
                                .then(|| view.dashboard.deadline())
                                .flatten(),
                        )
                        .min()
                }) else {
                    break;
                };
                refresh_deadline = deadline;
                // Yield to GPUI input/render and timer tasks between slices.
                cx.background_executor()
                    .timer(Duration::from_millis(1))
                    .await;
            }
        })
        .detach();
        if !offline && let Some(timer_wake) = service.take_automation_timer_wake() {
            cx.spawn(async move |this, cx| {
                use std::{
                    future::{Future, poll_fn},
                    pin::pin,
                    task::Poll,
                };
                loop {
                    let Ok(next) = this.update(cx, |view, cx| {
                        let started = Instant::now();
                        view.dispatch_ui_timer_ready();
                        // Reliable ACK handling is upstream in AppService.
                        // Keep trust expiry and local draft/route authorization
                        // ahead of every tick, but do not wait for rendering.
                        view.preferences.mcp_resident.expire_pending_connections();
                        let changed_before = view.validate_live_repeats(cx);
                        let timer_changed = view.service.automation_tick_timers(Instant::now());
                        let events =
                            view.drain_event_slice(started, cx.background_executor().now());
                        let changed = view.validate_live_repeats(cx) | changed_before;
                        if changed || timer_changed {
                            cx.notify();
                        } else {
                            events.publish(cx);
                        }
                        view.service.automation_timer_next_wake()
                    }) else {
                        break;
                    };
                    if let Some(deadline) = next {
                        let wait = cx
                            .background_executor()
                            .timer(deadline.saturating_duration_since(Instant::now()));
                        let mut elapsed = pin!(wait);
                        let mut signalled = pin!(timer_wake.recv_async());
                        if !poll_fn(|cx| {
                            if let Poll::Ready(signal) = signalled.as_mut().poll(cx) {
                                return Poll::Ready(signal.is_ok());
                            }
                            elapsed.as_mut().poll(cx).map(|()| true)
                        })
                        .await
                        {
                            break;
                        }
                    } else if timer_wake.recv_async().await.is_err() {
                        break;
                    }
                }
            })
            .detach();
        }
        cx.spawn(async move |this, cx| {
            loop {
                match this.update(cx, |view, cx| {
                    let second = view.terminal_clock.elapsed().as_secs();
                    let show_clock = (view.route.is_device()
                        || (view.route == Route::Protocols && !view.is_mock())
                        || view.preferences.backdrop.polling())
                        && second != view.status_second;
                    if second != view.status_second
                        && view
                            .preferences
                            .appearance_for(view.route)
                            .refresh_system_accent()
                    {
                        view.refresh_effective_theme(cx);
                    }
                    if second != view.status_second {
                        pages::settings::check_if_due(view, cx);
                    }
                    view.status_second = second;
                    view.poll_uart_modem_indicators(Instant::now());
                    let events =
                        view.drain_event_slice(Instant::now(), cx.background_executor().now());
                    let modbus_changed =
                        !view.is_mock() && view.service.modbus_tick(Instant::now());
                    let factory_busy = view.service.factory_busy();
                    if factory_busy {
                        view.service.tick_factory_jobs();
                    }
                    let pending = view.service.modbus_remote_pending_writes();
                    let next_pending = (pending.first().map(|p| p.id), pending.len());
                    let approval_changed = view.remote_modbus_pending != next_pending;
                    view.remote_modbus_pending = next_pending;
                    view.collect_network_notices();
                    view.poll_protocol_csv_errors();
                    let dashboard_changed = (view.route == Route::Protocols
                        && view.poll_dashboard())
                        | view.poll_board(cx);
                    view.flush_operation_notices(cx);
                    if (!view.is_mock()
                        && (view.validate_live_repeats(cx)
                            | view.service.automation_tick_non_timers(Instant::now())))
                        | (view.is_mock() && view.devices_ui.tick(cx))
                        | (modbus_changed && view.route == Route::Protocols)
                        | (factory_busy && view.route == Route::Protocols)
                        | dashboard_changed
                        | approval_changed
                        | show_clock
                    {
                        cx.notify();
                    } else {
                        events.publish(cx);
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

        // Enumerate once for the explicit hardware landing page. Never open an endpoint.
        // Offline previews and fixtures still perform no discovery on startup.
        let (available_ports, scan_error) = if offline
            || protocol_probe_enabled()
            || synthetic_gh_plot()
            || workspace_probe_enabled()
            || real_gh_plot()
        {
            (Vec::new(), None)
        } else {
            match service.scan_serial_checked() {
                Ok(ports) => (ports, None),
                Err(error) => (Vec::new(), Some(error.to_string())),
            }
        };
        let active_port = available_ports
            .first()
            .map(|p| p.port_name.clone())
            .unwrap_or_else(|| {
                if offline {
                    "COM1".into()
                } else {
                    String::new()
                }
            });

        let terminal_input = Self::new_terminal_input(window, cx);
        let mut app = Self {
            service,

            events,
            event_continue,
            event_drain_pending: false,
            event_dispatch_deferred: false,
            event_fairness: event_budget::DeferredFairness::default(),
            event_fair_cursor: None,
            event_refresh: event_budget::RefreshGate::default(),
            runtime_log_failed: runtime_log::failed(),
            session_log: runtime_log::SessionEvents::default(),
            devices: vec![DeviceTab {
                device_id: 0,
                port_name: active_port.clone(),
                connected: false,
            }],
            live_tab: None,
            live_wire: (0, 0),
            live_editor: None,
            live_drafts: HashMap::new(),
            live_configs: HashMap::new(),
            active_port: active_port.clone(),
            available_ports,
            scan_error,
            route: if offline { Route::Home } else { Route::Uart },
            language,
            theme,
            system_theme,
            kit_style: None,
            views: HashMap::new(),
            plot_paused: false,
            last_error: None,
            operation_notices: operation_notice::NoticeQueue::default(),
            remote_modbus_pending: (None, 0),
            serial_params: ConnectParams {
                port_name: active_port,
                ..ConnectParams::default()
            },
            terminal_clock: Instant::now(),
            status_second: 0,
            terminal_log: HashMap::new(),
            terminal_input,
            terminal_format: TerminalSendFormat::Text,
            terminal_auto_scroll: true,
            terminal_history: TerminalHistory::new(),
            terminal_history_cursor: None,
            terminal_input_error: None,
            terminal_scroll: ScrollHandle::default(),
            plot_y_min_input: cx.new(|cx| InputState::new(window, cx)),
            plot_y_max_input: cx.new(|cx| InputState::new(window, cx)),
            plot_y_error: None,
            layout_probe: None,
            material_report_pending: false,
            rail: state::navigation::Rail::initial(preferences.applied().main_sidebar_expanded),
            input: state::shell_input::ShellInput::new(window, cx),
            preferences,
            #[cfg(windows)]
            mcp_window: mcp_window::State::default(),
            toolbox: pages::tools::Toolbox::with_automation_root(automation_root),
            devices_ui: Default::default(),
            protocol_panel: pages::protocols::ProtocolPanel::new(window, cx),
            dashboard: Default::default(),
            plot_workspace: pages::plot::PlotWorkspace::new(window, cx, offline),
            searching: false,
            search,
            help_window: help::HelpWindow::default(),
            session_windows: session_windows::Dock::new(window),
        };
        if let Some(detail) = app.scan_error.clone() {
            app.report_operation_error(operation_notice::NoticeScope::Primary, detail);
        }
        if app.runtime_log_failed && !app.is_mock() {
            app.report_log_unavailable();
        }
        app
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
            self.live_configs.remove(&device_id);
            if self.live_tab == Some(device_id) {
                self.live_tab = None;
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
        let result = self.service.connect(params.clone()).map(|device_id| {
            if !self.is_mock() {
                self.live_configs.insert(device_id, params);
                self.live_tab = Some(device_id);
                self.active_port = port_name.clone();
            }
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
                self.report_operation_error(
                    operation_notice::NoticeScope::Primary,
                    error.to_string(),
                );
            }
        }
        let available = self.available_ports.clone();
        self.devices.retain(|device| {
            device.connected
                || available
                    .iter()
                    .any(|port| port.port_name == device.port_name)
        });
        if self.devices.is_empty() {
            self.devices.push(DeviceTab {
                device_id: 0,
                port_name: self
                    .available_ports
                    .first()
                    .map(|p| p.port_name.clone())
                    .unwrap_or_default(),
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
    /// A successful send records history and clears the field.
    pub fn submit_terminal_input(
        &mut self,
        device_id: DeviceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.is_mock()
            && (self.live_editor != Some(device_id)
                || self.route != Route::Uart
                || self.live_tab != Some(device_id)
                || !self.live_configs.contains_key(&device_id))
        {
            return;
        }
        let raw = self.terminal_input.read(cx).value().to_string();
        let locale = locale_id(self.language);
        match pages::terminal::parse_payload(&raw, self.terminal_format) {
            TerminalPayload::Empty => {
                self.terminal_input_error = None;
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
                    let message =
                        t!("send_failed", locale = locale, message = error.to_string()).to_string();
                    self.terminal_input_error = Some(message.clone());
                    self.report_operation_error(
                        operation_notice::NoticeScope::Window(window.window_handle()),
                        message,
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
        if self.terminal_format.is_hex() {
            pages::terminal::clean_hex_input(&self.terminal_input, window, cx);
        }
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
        self.preferences.sync_theme_mode(mode);
        self.service.settings_mut().set_theme_mode(mode);
        self.refresh_effective_theme(cx);
        cx.notify();
    }

    fn refresh_effective_theme(&mut self, cx: &mut Context<Self>) {
        self.sync_visual_theme(cx);
        cx.notify();
    }

    fn visual_font_size(&self) -> u8 {
        let size = self.preferences.appearance_for(self.route).size;
        if size == self.preferences.applied().size {
            self.service.settings().font_size()
        } else {
            size
        }
    }

    fn sync_visual_theme(&mut self, cx: &mut Context<Self>) {
        let visual = self.preferences.appearance_for(self.route);
        self.theme = resolve_theme(visual.theme_mode(), self.system_theme);
        let mut surfaces = theme::glass::ControlSurfaces::new(
            self.preferences.has_artwork(self.route),
            self.preferences.glass_active(self.route),
            visual.component_transparency,
        );
        surfaces.list =
            ui::list_style::Profile::new(visual.material, visual.contrast, surfaces.glass);
        let style = (
            self.theme,
            self.ui_tokens(),
            self.visual_font_size(),
            self.preferences.interface_family(self.route).to_owned(),
            surfaces,
        );
        // Applying a kit theme triggers a redraw. Never reapply an unchanged palette.
        if self.kit_style.as_ref() != Some(&style) {
            theme::legacy::apply_family(cx, style.0, style.1, style.2, &style.3, style.4);
            self.kit_style = Some(style);
        }
    }

    pub fn set_language_choice(&mut self, language: Language, cx: &mut Context<Self>) {
        self.preferences.sync_language(language);
        self.language = self.preferences.applied().language();
        self.service.settings_mut().set_language(self.language);
        cx.notify();
    }

    pub fn set_last_error(&mut self, error: impl Into<String>) {
        let message = error.into();
        self.last_error = Some(message.clone());
        self.report_operation_error(operation_notice::NoticeScope::Primary, message);
    }

    pub(crate) fn report_operation_error(
        &mut self,
        scope: operation_notice::NoticeScope,
        message: impl Into<String>,
    ) {
        let caption = if self.language == Language::English {
            "Operation failed"
        } else {
            "操作失败"
        };
        self.enqueue_notice(
            operation_notice::Notice::new(operation_notice::NoticeKind::Error, caption, message)
                .scope(scope)
                .dedup_displayed_incident(),
        );
    }

    fn report_log_unavailable(&mut self) {
        let (title, detail) = if self.language == Language::English {
            (
                "Application log unavailable",
                "Check the application log folder and storage permissions.",
            )
        } else {
            ("应用日志不可用", "请检查应用日志目录及存储权限。")
        };
        self.enqueue_notice(operation_notice::Notice::new(
            operation_notice::NoticeKind::Warn,
            title,
            detail,
        ));
    }

    pub(crate) fn sync_storage(&mut self) {
        let applied = self.preferences.applied();
        let root = applied.storage_root();
        let level = applied.app_log_level;
        let folder = applied.path.clone();
        self.update_recording_folder(&folder);
        if let Some(root) = &root {
            self.service
                .settings_mut()
                .set_data_path(root.join("data").to_string_lossy().into_owned());
        }
        runtime_log::configure(root.map(runtime_log::directory), level);
        runtime_log::emit(runtime_log::Event::PreferencesApplied);
    }

    pub fn goto(&mut self, route: Route) {
        if self.route == Route::Dashboard && route != self.route {
            self.dashboard.finish_edit();
        }
        if route != self.route {
            self.retire_primary_stream_ime();
        }
        if self.route == Route::Settings && route != Route::Settings {
            self.preferences.cancel_storage_picker();
        }
        if self.route == Route::Protocols && route != Route::Protocols {
            self.protocol_panel.cancel_modbus_preview(&mut self.service);
        }
        if route != Route::Protocols {
            self.protocol_panel.from_plot = false;
            self.protocol_panel.dismiss_previews();
        }
        self.dismiss_search_for_navigation();
        if self.route != route {
            runtime_log::emit(runtime_log::Event::Navigate(route));
            if self.route == Route::Plot {
                self.plot_workspace.dismiss_import();
            }
        }
        self.route = route;
        if route == Route::Plot && !self.is_mock() {
            self.sync_uart_plot();
        }
    }

    pub fn adjust_font_size(&mut self, delta: i16) {
        let current = i16::from(self.service.settings().font_size());
        let next = current.saturating_add(delta).clamp(10, 24) as u8;
        let settings = self.service.settings_mut();
        settings.set_font_size(next);
        settings.save();
    }

    pub fn reset_data_path(&mut self) {
        if let Some(root) = platform_paths::default_recording_root() {
            let settings = self.service.settings_mut();
            settings.set_data_path(root.join("data").to_string_lossy().into_owned());
            settings.save();
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.rail.toggle();
        cx.notify();
    }

    /// All dispatch entrances respect a pending GUI FIFO slice. If an L0
    /// wake was consumed while deferring dispatch, explicitly re-arm once
    /// this backlog is exhausted; the existing per-device ordering is kept.
    fn dispatch_ui_ready(&mut self) {
        if self.is_mock() {
            return;
        }
        if self.event_drain_pending {
            self.defer_ui_dispatch();
        } else {
            self.event_dispatch_deferred = false;
            self.service.dispatch_ready();
        }
    }

    fn defer_ui_dispatch(&mut self) {
        self.event_dispatch_deferred = true;
        // One ordinary raw event after each eight busy GUI slices, selecting
        // the next ready exact session. This remains a small allowance even
        // if a busy pending timer route keeps the GUI FIFO nonempty.
        if self.event_fairness.take_turn()
            && let Some(key) = self
                .service
                .dispatch_deferred_ui_one(self.event_fair_cursor)
        {
            self.event_fair_cursor = Some(key);
        }
    }

    fn dispatch_ui_timer_ready(&mut self) {
        if !self.is_mock() && self.event_drain_pending {
            // Only pending timer sessions may bypass *deferral*, not their
            // own ordered L0 queue. Never do this for pure UI continuations.
            self.service.dispatch_pending_timer_ready();
            self.defer_ui_dispatch();
        } else {
            self.dispatch_ui_ready();
        }
    }

    #[cfg(all(test, feature = "fixture-driver"))]
    fn drain_events(&mut self, refresh_now: Instant) -> EventRefresh {
        self.drain_event_slice(Instant::now(), refresh_now)
    }

    fn drain_event_slice(&mut self, started: Instant, refresh_now: Instant) -> EventRefresh {
        let mut budget = event_budget::DrainBudget::new(started);
        let hardware = !self.is_mock();
        let mut samples = false;
        self.preferences.mcp_resident.expire_pending_connections();
        let mut changed = hardware
            && (self.poll_tcp_listener_tabs() | self.poll_captures() | self.poll_mqtt_recovery());
        let log_failed = runtime_log::failed();
        if log_failed != self.runtime_log_failed {
            self.runtime_log_failed = log_failed;
            changed |= self.route == Route::Settings;
            if log_failed && !self.is_mock() {
                self.report_log_unavailable();
            }
        }
        while budget.can_take(Instant::now()) {
            let Ok(event) = self.events.try_recv() else {
                break;
            };
            budget.record();
            self.preferences.mcp_resident.observe(&event);
            if let Some(event) = self.session_log.event(&event) {
                runtime_log::emit(event);
            }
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
                    self.protocol_panel.retire_live(device_id);
                    if self.live_configs.remove(&device_id).is_none()
                        && self.service.mode() == ServiceMode::Hardware
                    {
                        continue;
                    }
                    if self.live_tab == Some(device_id) {
                        self.live_tab = None;
                    }
                    self.views.remove(&device_id);
                    self.terminal_log.remove(&device_id);
                    if reason != "closed" && reason != "disconnected" {
                        self.report_operation_error(
                            operation_notice::NoticeScope::Tab(Route::Uart, device_id),
                            reason.clone(),
                        );
                    }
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
                        self.report_operation_error(
                            operation_notice::NoticeScope::Tab(Route::Uart, device_id),
                            error.to_string(),
                        );
                        changed = true;
                    }
                }
                AppEvent::TextLine {
                    device_id,
                    direction,
                    line,
                } => {
                    if hardware && !self.live_configs.contains_key(&device_id) {
                        continue;
                    }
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
                    samples = true;
                }
                AppEvent::PlotPoint {
                    device_id,
                    channel,
                    ts,
                    value,
                    generation,
                } => {
                    if hardware && !self.live_configs.contains_key(&device_id) {
                        continue;
                    }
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
                    // L2 retains real samples keyed by session and field; only Mock
                    // needs this legacy aggregate from the UI.
                    if !hardware {
                        self.service.push_plot_sample(
                            &format!("device-{device_id}"),
                            PlotSample { ts, value },
                        );
                    }
                    samples = true;
                }
                AppEvent::FrameReceived { device_id, frame } => {
                    if self.live_configs.contains_key(&device_id) && frame.device_id == device_id {
                        samples |= self.devices_ui.accept_wire(
                            device_id,
                            frame.direction == Direction::Tx,
                            frame.raw,
                            pages::connect::wire_time(frame.timestamp),
                        );
                    }
                }
                AppEvent::Transport { session, event, .. } => {
                    let acquired = self
                        .dashboard
                        .observe_acquisition(session, &event, refresh_now);
                    changed |= acquired && self.route == Route::Dashboard;
                    let network_notice = self.devices_ui.transport_failure_notice(session, &event);
                    changed |= self.observe_serial_settings(session, &event);
                    let repeat_notice = self.devices_ui.repeat_timeout_notice(session, &event);
                    changed |= self.devices_ui.observe_repeat(session, &event);
                    if let Some((scope, message)) = repeat_notice {
                        self.report_operation_error(scope, message);
                    }
                    let is_data = matches!(&event, janus_services::TransportEvent::Data { .. });
                    let network_changed = self.devices_ui.observe_network(session, event);
                    if network_changed && let Some((scope, message)) = network_notice {
                        self.report_operation_error(scope, message);
                    }
                    if is_data {
                        samples |= network_changed;
                    } else {
                        changed |= network_changed;
                    }
                }
                AppEvent::Status { .. } => {}
            }
        }
        self.event_drain_pending = budget.needs_continuation(Instant::now());
        self.event_fairness
            .observe_slice(self.event_drain_pending, budget.processed());
        if self.event_drain_pending || self.event_dispatch_deferred {
            let _ = self.event_continue.try_send(());
        }
        if samples {
            let was_clean = self.event_refresh.next_deadline().is_none();
            self.event_refresh.mark_samples(refresh_now);
            if was_clean {
                // Timer/ticker callers may create a deadline while the wake
                // task is waiting. One coalesced signal re-arms its timer.
                let _ = self.event_continue.try_send(());
            }
        }
        let samples_due = self.event_refresh.take_due(refresh_now);
        let mut board_changed = false;
        let before_poll = self.dashboard.acquisition_deadline();
        let acquisition_changed = self
            .dashboard
            .tick_acquisition(&mut self.service, refresh_now);
        changed |= acquisition_changed && self.route == Route::Dashboard;
        if before_poll != self.dashboard.acquisition_deadline()
            && self.dashboard.acquisition_deadline().is_some()
        {
            let _ = self.event_continue.try_send(());
        }
        if self.route == Route::Dashboard {
            let before = self.dashboard.deadline();
            board_changed = self.dashboard.present(&self.service, refresh_now, changed);
            if before != self.dashboard.deadline() && self.dashboard.deadline().is_some() {
                let _ = self.event_continue.try_send(());
            }
        }
        let frozen_before = (hardware && samples_due && !changed)
            .then(|| self.plot_workspace.frozen_device_windows());
        if (changed || samples_due) && hardware {
            self.sync_uart_plot();
        }
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        {
            changed |= self.poll_local_mcp();
        }
        if changed {
            // Control/lifecycle transitions remain immediate after their
            // preceding FIFO data; do not reset a pending sample deadline.
            self.event_refresh.mark_control();
        }
        if self.event_refresh.take_control() {
            return EventRefresh::General;
        }
        if !samples_due {
            if board_changed {
                return EventRefresh::General;
            }
            return EventRefresh::None;
        }
        if let Some(before) = frozen_before.filter(|before| !before.is_empty()) {
            let after = self.plot_workspace.frozen_device_windows();
            let frozen = unchanged_frozen_windows(&before, &after);
            if !frozen.is_empty() {
                return EventRefresh::SamplesExcept(frozen);
            }
        }
        EventRefresh::General
    }

    pub(crate) fn ui_tokens(&self) -> ui::Tokens {
        let appearance = self.preferences.appearance_for(self.route);
        appearance.appearance_tokens(ui::Tokens::for_theme(self.theme))
    }

    /// Runs `f` with a page context that borrows `connected_ports`.
    ///
    /// `PageContext` only borrows for the duration of the call, so this keeps
    /// the derived port list alive exactly as long as the render needs it.
    fn with_page_context<R>(&self, f: impl FnOnce(&pages::PageContext<'_>) -> R) -> R {
        let connected_ports = self.connected_ports();
        let context = pages::PageContext {
            preferences: &self.preferences,
            toolbox: &self.toolbox,
            devices_ui: &self.devices_ui,
            service: &self.service,
            active: self.active_device(),
            view: self.views.get(&self.active_device().device_id),
            available_ports: &self.available_ports,
            scan_error: self.scan_error.as_deref(),
            last_error: self.last_error.as_deref(),
            language: self.language,
            theme: self.theme,
            tokens: self.ui_tokens(),
            plot_paused: self.plot_paused,
            serial_params: &self.serial_params,
            connected_ports: &connected_ports,
        };
        f(&context)
    }
}
impl Render for JanusApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.route == Route::Tools && self.toolbox.automation_open() {
            self.ensure_automation_storage(window, cx);
        }
        self.keep_detached_out_of_primary(cx);
        self.devices_ui.workspace_width = pages::workspace_width(self, window);
        if !self.is_mock() {
            self.sync_live_editor(window, cx);
            self.sync_hardware_console(window, cx);
            self.sync_network(window, cx);
            // Both visible counters consume one transport snapshot, even during a burst.
            self.live_wire = self
                .live_tab
                .and_then(|id| self.service.devices_stats(id))
                .unwrap_or_default();
        }
        self.sync_visual_theme(cx);
        self.rail.measure(
            self.language,
            self.visual_font_size() as f32,
            self.preferences.interface_family(self.route),
            window,
        );
        self.devices_ui.workspace_width = pages::workspace_width(self, window);
        if self.is_mock() {
            self.devices_ui.ensure_searches(self.language, window, cx);
        }
        if self.is_mock() && self.route.is_device() {
            self.devices_ui
                .sync_log(self.route.key(), &self.preferences, window, cx);
        }
        if self.route.is_device() {
            self.remember_selected_session();
        }
        if !self.is_mock() && matches!(self.route, Route::Home | Route::Plot) {
            self.input
                .update_recent_files(self.plot_workspace.recent_paths());
        }
        #[cfg(windows)]
        if theme::material::native_enabled() {
            let prefs = self.preferences.appearance_for(self.route);
            let (material, contrast, opacity, consent) = (
                prefs.material,
                prefs.contrast,
                prefs.opacity,
                if prefs.material == 5 {
                    prefs.native_transparent
                } else {
                    prefs.native_acrylic
                },
            );
            let tokens = prefs.tinted_shell(self.ui_tokens());
            self.preferences.backdrop.sync(
                window,
                (material, consent),
                contrast,
                opacity,
                &tokens,
                self.theme == ThemeMode::Dark,
            );
        }
        // A callback registered while staging can run before this render.
        // Snapshot only after sync, then signal capture on the following frame.
        if std::mem::take(&mut self.material_report_pending) {
            let values = self.preferences.appearance_for(self.route);
            let resolution = self
                .preferences
                .backdrop
                .current(values.material, values.contrast);
            let size = window.viewport_size();
            let report = format!(
                "JANUS_MATERIAL mode={:?} high={} native_acrylic={} width={} height={} dpi_scale={} {resolution:?}",
                self.theme,
                values.contrast,
                values.native_acrylic,
                f32::from(size.width),
                f32::from(size.height),
                window.scale_factor()
            );
            window.on_next_frame(move |_, _| eprintln!("{report}"));
        }
        let applied = self.preferences.applied();
        self.plot_workspace.set_new_document_defaults(
            applied.skip,
            applied.header,
            applied.stats,
            applied.linked,
            u32::from(applied.window),
        );
        if self.is_mock() {
            self.plot_workspace
                .sync_sources(self.protocol_panel.plot_sources());
        }
        if let Some(probe) = &self.layout_probe {
            // Hidden native windows may report the monitor size, not the requested client size.
            // Exercise the actual GPUI subtree within an explicit test viewport.
            let (width, height) = probe.1;
            probe
                .observe(div(), 0, state::layout::Part::Shell)
                .w(px(width))
                .h(px(height))
                .flex_shrink_0()
                .child(self.render_shell(window, cx))
                .into_any_element()
        } else {
            self.render_shell(window, cx).into_any_element()
        }
    }
}
mod mcp_resident;
#[cfg(windows)]
mod mcp_tray_windows;
#[cfg(windows)]
mod mcp_window;
mod operation_notice;
mod shell;

fn theme_for_appearance(appearance: WindowAppearance) -> ThemeMode {
    match appearance {
        WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
        WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
    }
}

fn resolve_theme(requested: ThemeMode, system: ThemeMode) -> ThemeMode {
    if requested == ThemeMode::System {
        system
    } else {
        requested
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

fn smoke_variant(value: Option<&str>) -> Result<Option<(Language, ThemeMode)>, &'static str> {
    let choices = match value {
        None => return Ok(None),
        Some("zh-light") => (Language::SimplifiedChinese, ThemeMode::Light),
        Some("zh-dark") => (Language::SimplifiedChinese, ThemeMode::Dark),
        Some("en-light") => (Language::English, ThemeMode::Light),
        Some("en-dark") => (Language::English, ThemeMode::Dark),
        _ => return Err("JANUS_SMOKE_VARIANT must be zh-light, zh-dark, en-light, or en-dark"),
    };
    Ok(Some(choices))
}

fn synthetic_gh_plot() -> bool {
    cfg!(debug_assertions) && std::env::args().any(|a| a == "--smoke-gh-plot-local")
}
fn real_gh_plot() -> bool {
    cfg!(debug_assertions)
        && std::env::args().any(|a| a == "--smoke-gh3220-plot")
        && std::env::var("JANUS_TEST_GH3220").as_deref() == Ok("GH3220_Nordic")
}
fn real_gh_smoke() -> bool {
    cfg!(windows)
        && std::env::args().any(|a| a == "--smoke-gh3220")
        && std::env::var("JANUS_TEST_GH3220").as_deref() == Ok("GH3220_Nordic")
}
fn protocol_probe_enabled() -> bool {
    cfg!(debug_assertions) && std::env::args().any(|a| a == "--smoke-protocol-local")
}
#[cfg(debug_assertions)]
#[derive(Default)]
struct WorkspaceProbe {
    stage: u8,
    binding: Option<janus_services::StreamBinding>,
    frame: u8,
    reported: bool,
}

fn workspace_probe_enabled() -> bool {
    cfg!(debug_assertions) && std::env::args().any(|a| a == "--smoke-protocol-workspace-local")
}

/// Even a transitive feature enabling the Kit driver cannot bypass our opt-in.
/// Check the inherited environment before the first gpui_kit::open_window.
fn fixture_driver_allowed(
    args: &[std::ffi::OsString],
    transport: Option<&std::ffi::OsStr>,
    backend: Option<&std::ffi::OsStr>,
    enabled: bool,
    material_probe: bool,
) -> Result<bool, &'static str> {
    let requested = args.iter().any(|arg| arg == "--fixture-driver");
    if !requested && transport.is_none() {
        return Ok(false);
    }
    if enabled
        && !material_probe
        && matches!(args, [arg] if arg == "--fixture-driver")
        && transport == Some("stdin".as_ref())
        && backend == Some("mock".as_ref())
    {
        return Ok(true);
    }
    Err(
        "Driver requires a debug fixture-driver build, only --fixture-driver, JANUS_BACKEND=mock and GPUI_KIT_DRIVER=stdin",
    )
}

/// Collect GPUI draw and submission timings without driving the render loop.
#[cfg(all(windows, feature = "frame-timing"))]
fn start_frame_timing() {
    use gpui_kit::profiler::{FrameEvent, FrameTimingCollector, set_trace_enabled};
    use std::{
        collections::HashMap,
        fs::OpenOptions,
        io::{BufWriter, Write},
        path::PathBuf,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    const MAX_DURATION: Duration = Duration::from_secs(120);
    const POLL: Duration = Duration::from_millis(125);
    const MAX_EVENTS: usize = 30_000;

    // Explicit absolute destination only; never truncate an existing file.
    let Some(path) = std::env::var_os("JANUS_FRAME_TIMING_PATH").map(PathBuf::from) else {
        return;
    };
    if !path.is_absolute() {
        eprintln!("JANUS_FRAME_TIMING_PATH must be absolute");
        return;
    }
    let Ok(file) = OpenOptions::new().write(true).create_new(true).open(path) else {
        eprintln!("Could not create a new frame timing file");
        return;
    };

    struct TraceGuard(bool);
    impl Drop for TraceGuard {
        fn drop(&mut self) {
            if self.0 {
                set_trace_enabled(false);
            }
        }
    }

    let started = Instant::now();
    let origin = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros();
    let mut collector = FrameTimingCollector::new();
    let trace = TraceGuard(set_trace_enabled(true));
    let worker = std::thread::Builder::new()
        .name("janus-frame-timing".into())
        .spawn(move || -> std::io::Result<()> {
            let _trace = trace;
            let mut out = BufWriter::new(file);
            writeln!(out, "# unix_origin_us={origin}")?;
            writeln!(
                out,
                "window,event,start_us,duration_us,interval_us,invalidations,request_layout_us,prepaint_us,paint_us"
            )?;
            out.flush()?;
            let mut previous = HashMap::<(u64, bool), Instant>::new();
            let mut count = 0;
            while started.elapsed() < MAX_DURATION && count < MAX_EVENTS {
                std::thread::sleep(POLL);
                for event in collector.collect_unseen() {
                    let (id, present, start, end, draw) = match event {
                        FrameEvent::Draw(t) => (
                            t.window_id.as_u64(),
                            false,
                            t.draw_start,
                            t.draw_end,
                            Some((t.invalidations, t.phases)),
                        ),
                        FrameEvent::Present(t) => (
                            t.window_id.as_u64(),
                            true,
                            t.present_start,
                            t.present_end,
                            None,
                        ),
                    };
                    let event = if present { "present" } else { "draw" };
                    let offset = start.saturating_duration_since(started).as_micros();
                    let duration = end.saturating_duration_since(start).as_micros();
                    write!(out, "{id},{event},{offset},{duration},")?;
                    if let Some(last) = previous.insert((id, present), start) {
                        write!(out, "{}", start.saturating_duration_since(last).as_micros())?;
                    }
                    write!(out, ",")?;
                    if let Some((invalidations, phases)) = draw {
                        write!(
                            out,
                            "{invalidations},{},{},{}",
                            phases.request_layout.as_micros(),
                            phases.prepaint.as_micros(),
                            phases.paint.as_micros(),
                        )?;
                    } else {
                        write!(out, ",,,")?;
                    }
                    writeln!(out)?;
                    count += 1;
                    if count == MAX_EVENTS {
                        break;
                    }
                }
                out.flush()?;
            }
            Ok(())
        });
    if worker.is_err() {
        eprintln!("Could not start frame timing worker");
    }
}

pub fn run() {
    janus_services::rtt::set_vendor_reporter(runtime_log::rtt_vendor);
    #[cfg(windows)]
    if update_install::entry() {
        return;
    }
    let fixture_driver = fixture_driver_allowed(
        &std::env::args_os().skip(1).collect::<Vec<_>>(),
        cfg!(debug_assertions)
            .then(|| std::env::var_os("GPUI_KIT_DRIVER"))
            .flatten()
            .as_deref(),
        std::env::var_os("JANUS_BACKEND").as_deref(),
        cfg!(all(debug_assertions, feature = "fixture-driver")),
        theme::material::probe_enabled(),
    )
    .unwrap_or_else(|error| {
        eprintln!("{error}");
        std::process::exit(2);
    });
    if std::env::args().any(|a| a == "--smoke-protocol-workspace-local")
        && (!workspace_probe_enabled()
            || std::env::args()
                .filter(|a| a.starts_with("--smoke") || a.starts_with("--parity"))
                .count()
                != 1
            || std::env::var("JANUS_BACKEND").is_ok_and(|mode| mode != "hardware"))
    {
        eprintln!("Unavailable or conflicting protocol workspace diagnostics");
        std::process::exit(2);
    }
    if std::env::args().any(|a| a == "--smoke-gh3220-plot" || a == "--smoke-gh-plot-local")
        && ((!real_gh_plot() && !synthetic_gh_plot())
            || std::env::args()
                .filter(|a| a.starts_with("--smoke") || a.starts_with("--parity"))
                .count()
                != 1)
    {
        eprintln!("Unavailable or conflicting GH plot diagnostics");
        std::process::exit(2);
    }
    if std::env::args().any(|a| a == "--smoke-gh3220")
        && (!real_gh_smoke()
            || std::env::args()
                .filter(|a| a.starts_with("--smoke") || a.starts_with("--parity"))
                .count()
                != 1)
    {
        eprintln!("Unavailable or conflicting GH3220 diagnostics");
        std::process::exit(2);
    }
    let protocol_tearoff =
        workspace_probe_enabled() && std::env::var_os("JANUS_SMOKE_PROTOCOL_TEAROFF").is_some();
    let gh_smoke = real_gh_plot() || real_gh_smoke();
    let live_smoke = gh_smoke || std::env::args().any(|arg| arg == "--smoke-hardware");
    let focused_smoke = std::env::args().any(|arg| arg == "--smoke-plot-terminal");
    let ota_smoke = std::env::args().any(|arg| arg == "--smoke-ota");
    let automation_smoke = std::env::args().any(|arg| arg == "--smoke-automation");
    let smoke = ota_smoke
        || automation_smoke
        || focused_smoke
        || std::env::args().any(|arg| arg == "--smoke-mock");
    let parity = std::env::args().find_map(|arg| arg.strip_prefix("--parity=").map(str::to_owned));
    if parity
        .as_deref()
        .is_some_and(|id| smoke || !state::parity::supported(id))
    {
        eprintln!("Unsupported parity fixture or combination with --smoke-mock");
        std::process::exit(2);
    }
    let fixture_mode =
        fixture_driver || smoke || parity.is_some() || theme::material::probe_enabled();
    if live_smoke && fixture_mode {
        eprintln!("Hardware smoke cannot run with fixtures");
        std::process::exit(2);
    }
    let mode = startup_mode(std::env::var("JANUS_BACKEND").ok().as_deref(), fixture_mode)
        .unwrap_or_else(|err| {
            eprintln!("{err}");
            std::process::exit(2)
        });
    let variant = if fixture_mode {
        smoke_variant(std::env::var("JANUS_SMOKE_VARIANT").ok().as_deref()).unwrap_or_else(
            |error| {
                eprintln!("{error}");
                std::process::exit(2)
            },
        )
    } else {
        None
    };
    // The log guard lives for the whole event loop, but is created only inside
    // the same consent-approved path that initializes Janus and its transports.
    let runtime_log = std::rc::Rc::new(std::cell::RefCell::new(None));
    let startup_log = std::rc::Rc::clone(&runtime_log);
    // The app draws its own title bar: the window keeps a transparent
    // client-side decoration so dragging, resizing and the window controls
    // stay native, while the look is fully ours.
    let (width, height) = state::layout::initial_size(
        fixture_mode
            || protocol_probe_enabled()
            || synthetic_gh_plot()
            || workspace_probe_enabled(),
        std::env::var("JANUS_SMOKE_SIZE").ok().as_deref(),
    );
    let main_options = move |cx: &App| WindowOptions {
        show: !fixture_driver && !smoke && !live_smoke && !protocol_tearoff,
        focus: !fixture_driver && !smoke && !live_smoke && !protocol_tearoff,
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(width), px(height)),
            cx,
        ))),
        window_min_size: Some(size(
            px(ui::design::shell::MIN_WINDOW_WIDTH),
            px(ui::design::shell::MIN_WINDOW_HEIGHT),
        )),
        titlebar: Some(TitlebarOptions {
            title: Some("Janus".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        app_owns_titlebar_drag: false,
        ..Default::default()
    };
    let launch =
        move |cx: &mut App, gated: Option<(AnyWindowHandle, Entity<privacy::PrivacyGate>)>| {
            let preferences = if fixture_mode || workspace_probe_enabled() {
                pages::settings::Preferences::fixture()
            } else {
                pages::settings::Preferences::load_local()
            };
            // Keep all explicit fixture entry points isolated from the user's log files.
            let started_log = (!fixture_mode
                && !std::env::args()
                    .any(|arg| arg.starts_with("--smoke") || arg.starts_with("--probe")))
            .then(runtime_log::start)
            .flatten();
            if started_log.is_some() {
                let _ = janus_core::diagnostic::install_sink(runtime_log::diagnostic);
                let applied = preferences.applied();
                runtime_log::configure(
                    applied.storage_root().map(runtime_log::directory),
                    applied.app_log_level,
                );
                runtime_log::emit(runtime_log::Event::Started);
                #[cfg(windows)]
                update_install::diagnostic_log_ready();
                let previous = std::panic::take_hook();
                std::panic::set_hook(Box::new(move |info| {
                    runtime_log::panic_marker();
                    previous(info);
                }));
            }
            #[cfg(all(windows, feature = "frame-timing"))]
            start_frame_timing();
            *startup_log.borrow_mut() = started_log;

            let build = move |window: &mut Window, cx: &mut App| {
                cx.new(|cx| {
                    let mut app =
                        JanusApp::new(window, cx, AppService::with_mode(mode), preferences);
                    if fixture_driver {
                        app.preferences.stage_scene("settings-about");
                        app.goto(Route::Settings);
                    }
                    if !fixture_driver && !smoke && !live_smoke && !protocol_tearoff {
                        if !app.is_mock() {
                            app.input.load_history(platform_paths::config_dir());
                        }
                        mcp_resident::restore(&mut app, window, cx);
                    }
                    app
                })
            };
            let opening = if let Some((handle, gate)) = gated {
                Task::ready(handle.update(cx, |_, window, cx| {
                    let app = build(window, cx);
                    gate.update(cx, |gate, cx| gate.enter(app.clone(), cx));
                    (handle, app)
                }))
            } else {
                gpui_kit::open_window(main_options(cx), cx, build)
            };
            cx.spawn(async move |cx| {
                let (handle, app) = opening.await.expect("failed to open the Janus window");
                #[cfg(not(windows))]
                {
                    let app=app.downgrade();
                    let _=cx.update(|cx|handle.update(cx,|_,window,cx|{
                        window.on_window_should_close(cx,move|window,cx|{
                            app.update(cx,|app,cx|!app.guard_factory_close(window,cx)&&!app.guard_dashboard_close(window,cx)).unwrap_or(true)
                        });
                    }));
                }
                #[cfg(windows)]
                {
                    let app = app.downgrade();
                    let _ = cx.update(|cx| handle.update(cx, |_, window, cx| mcp_window::install(window, cx, app)));
                }
                #[cfg(windows)]
                if theme::material::native_enabled() {
                    // WindowState::style paints the opaque kit background beneath Janus.
                    // Base Root applies its own style last. Override only this window,
                    // leaving the theme (including menus) and opaque fallbacks intact.
                    cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            base::Root::update(window, cx, |root, _, cx| {
                                root.style().background = Some(rgba(0).into());
                                cx.notify();
                            });
                            window.refresh();
                            if theme::material::probe_enabled() {
                                eprintln!("JANUS_BACKDROP_PROBE kit_root=transparent");
                            }
                        })
                    }).expect("failed to configure the Janus window root");
                }
                #[cfg(debug_assertions)]
                if synthetic_gh_plot() && mode==ServiceMode::Hardware && !fixture_mode {
                    if let Ok(Some((language,theme)))=smoke_variant(std::env::var("JANUS_SMOKE_VARIANT").ok().as_deref()){
                        cx.update(|cx| app.update(cx,|a,cx|{a.set_language_choice(language,cx);a.set_theme_mode(theme,cx);}));
                    }
                    let seconds=std::env::var("JANUS_PROTOCOL_REVIEW_SECS").ok().and_then(|s|s.parse::<u64>().ok()).unwrap_or(15).clamp(10,45);
                    for step in 1..=seconds*20{
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if cx.update(|cx|handle.update(cx,|_,window,cx|{
                            app.update(cx,|model,cx|{model.synthetic_functions(step,seconds*20);cx.notify();});
                            window.refresh();window.draw(cx).clear(cx);
                        }).is_err()){break}
                    }
                    cx.update(|cx|cx.quit());
                    return;
                }
                #[cfg(debug_assertions)]
                if workspace_probe_enabled() && !live_smoke && !fixture_mode && mode == ServiceMode::Hardware {
                    let mut probe = WorkspaceProbe::default();
                    if let Ok(Some((language,theme))) = smoke_variant(std::env::var("JANUS_SMOKE_VARIANT").ok().as_deref()) {
                        cx.update(|cx| app.update(cx, |a,cx| { a.set_language_choice(language,cx); a.set_theme_mode(theme,cx); }));
                    }
                    for _ in 0..if protocol_tearoff { 40 } else { 1200 } {
                        cx.background_executor().timer(Duration::from_millis(250)).await;
                        if !cx.update(|cx| {
                            let keep = app.update(cx, |model,cx| model.workspace_probe_tick(&mut probe,cx));
                            if protocol_tearoff {
                                handle.update(cx, |_, window, cx| {
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                }).expect("draw hidden protocol setup");
                            }
                            keep
                        }) {
                            break;
                        }
                        if protocol_tearoff && probe.reported {
                            Box::pin(session_windows::smoke_protocol(&app, handle, cx, probe.binding.unwrap(), width, height)).await;
                            cx.update(|cx| cx.quit());
                            return;
                        }
                    }
                    assert!(!protocol_tearoff, "protocol tear-off fixture did not become ready");
                    return;
                }
                #[cfg(debug_assertions)]
                if protocol_probe_enabled() && !live_smoke && !fixture_mode && mode==ServiceMode::Hardware {
                    if let Ok(Some((language,theme)))=smoke_variant(std::env::var("JANUS_SMOKE_VARIANT").ok().as_deref()){
                        cx.update(|cx| app.update(cx,|a,cx|{a.set_language_choice(language,cx);a.set_theme_mode(theme,cx);}));
                    }
                    let mut step=0;
                    // 60 steps per page; an opt-in review window avoids losing the
                    // first view on a slow accessibility client. Never affects normal startup.
                    let seconds=std::env::var("JANUS_PROTOCOL_REVIEW_SECS").ok()
                        .and_then(|s|s.parse::<u64>().ok()).unwrap_or(15).clamp(10,45);
                    let deadline=Instant::now()+Duration::from_secs(2*seconds+40);
                    loop {
                        cx.background_executor().timer(Duration::from_millis(seconds*1000/60)).await;
                        if cx.update(|cx|handle.update(cx,|_,window,cx|{
                            window.refresh();window.draw(cx).clear(cx);
                            app.update(cx,|model,cx|model.protocol_probe(&mut step,window,cx))
                        }).expect("protocol window")){break}
                        assert!(Instant::now()<deadline,"protocol smoke timeout {step}");
                    }
                    cx.update(|cx|cx.quit());
                    return;
                }
                #[cfg(debug_assertions)]
                if std::env::args().any(|a|a=="--smoke-mqtt-local") && !live_smoke && !fixture_mode && mode==ServiceMode::Hardware {
                    cx.update(|cx|app.update(cx,|a,cx|{a.goto(Route::Mqtt);cx.notify()}));
                    let deadline=Instant::now()+Duration::from_secs(20);
                    let mut step=0;
                    loop {
                        cx.background_executor().timer(Duration::from_millis(75)).await;
                        if cx.update(|cx|handle.update(cx,|_,window,cx|{
                            window.refresh();window.draw(cx).clear(cx);app.update(cx,|model,cx|model.mqtt_probe_step(&mut step,window,cx))
                        }).unwrap_or(true)){break}
                        if Instant::now()>=deadline{eprintln!("JANUS_MQTT_LOCAL_TIMEOUT {step}");break}
                    }
                    return;
                }
                if gh_smoke {
                    cx.update(|cx|{
                        assert!(!app.read(cx).is_mock());
                        app.update(cx,|model,cx|{model.goto(Route::Ble);cx.notify();});
                        handle.update(cx,|_,window,cx|{window.refresh();window.draw(cx).clear(cx);}).unwrap();
                        app.update(cx,|model,cx|model.start_scan(cx));
                    });
                    let deadline=Instant::now()+Duration::from_secs(75);
                    let mut sent=None;
                    loop{
                        cx.background_executor().timer(Duration::from_millis(40)).await;
                        if cx.update(|cx|handle.update(cx,|_,window,cx|{
                            window.refresh();window.draw(cx).clear(cx);app.update(cx,|model,cx|model.check_gh(&mut sent,window,cx))
                        }).unwrap()){break}
                        if Instant::now()>=deadline{eprintln!("GH3220 timeout");break}
                    }
                    cx.update(|cx|cx.quit());
                    return;
                }
                if live_smoke {
                    if std::env::var_os("JANUS_SMOKE_BLE_SCAN").is_some() {
                        cx.update(|cx| handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| { model.goto(Route::Ble); cx.notify(); });
                            window.refresh();
                            window.draw(cx).clear(cx);
                            app.update(cx, |model, cx| model.smoke_start_ble_scan(cx));
                        }).expect("open BLE scan workspace"));
                        let started = Instant::now();
                        let mut first = None;
                        loop {
                            cx.background_executor().timer(Duration::from_millis(35)).await;
                            let (running, count) = cx.update(|cx| handle.update(cx, |_, window, cx| {
                                window.refresh();
                                window.draw(cx).clear(cx);
                                app.read(cx).smoke_ble_scan_state(cx).expect("native BLE scan")
                            }).expect("draw BLE device list"));
                            if running && count > 0 {
                                first.get_or_insert(started.elapsed());
                            }
                            if !running {
                                let first = first.expect("BLE device list must populate before scan completes");
                                eprintln!("JANUS_BLE_SCAN_OK first_ms={} finished_ms={} count={count}",
                                    first.as_millis(), started.elapsed().as_millis());
                                break;
                            }
                            assert!(started.elapsed() < Duration::from_secs(18), "BLE scan timed out");
                        }
                    }
                    if let Some(path) = std::env::var_os("JANUS_SMOKE_CSV") {
                        let path = std::path::PathBuf::from(path);
                        let mut first = None;
                        // Drive the same local loader used by the welcome page and
                        // picker. Reopening the exact file must select the same tab.
                        let paths = [path.clone(), path].into_iter().chain(
                            std::env::var_os("JANUS_SMOKE_CSV_SECOND").map(std::path::PathBuf::from),
                        );
                        for (attempt, path) in paths.enumerate() {
                            cx.update(|cx| handle.update(cx, |_,window,cx| {
                                app.update(cx, |a,cx| {
                                    a.goto(Route::Plot);
                                    a.plot_workspace.reopen(path.clone(),window,cx);
                                    cx.notify();
                                });
                                window.refresh();
                                window.draw(cx).clear(cx);
                            }).expect("CSV preview window"));
                            let deadline = Instant::now() + Duration::from_secs(15);
                            let result = loop {
                                cx.background_executor().timer(Duration::from_millis(25)).await;
                                let found = cx.update(|cx| handle.update(cx, |_,window,cx| {
                                    let found = app.update(cx, |a,cx| {
                                        let found = a.plot_workspace.smoke_csv_result();
                                        if found.as_ref().is_ok_and(Option::is_some) {cx.notify();}
                                        found
                                    }).expect("read local CSV");
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                    found
                                }).expect("CSV plot window"));
                                if let Some(ready) = found {break ready;}
                                assert!(Instant::now() < deadline, "CSV import timed out");
                            };
                            let [tab, tabs, rows, columns] = result;
                            assert_eq!(tabs, if attempt < 2 { 1 } else { 2 });
                            assert!(rows > 0 && columns > 0);
                            if attempt < 2 {
                                assert_eq!(*first.get_or_insert(tab),tab);
                            } else {
                                assert_ne!(first, Some(tab));
                            }
                            cx.update(|cx| app.update(cx, |a,cx| {
                                a.goto(Route::Home);
                                a.goto(Route::Plot);
                                assert_eq!(a.plot_workspace.active_tab(), tab);
                                cx.notify();
                            }));
                            if attempt == 0 && std::env::var_os("JANUS_SMOKE_CSV_DIALOG").is_some() {
                                let deadline = Instant::now() + Duration::from_secs(15);
                                let mut phase = 0;
                                loop {
                                    cx.background_executor().timer(Duration::from_millis(30)).await;
                                    let done = cx.update(|cx| handle.update(cx, |_,window,cx| {
                                        let done = app.update(cx, |a,cx| {
                                            let before = phase;
                                            let done = a.plot_workspace.smoke_csv_dialog(tab,&mut phase,window,cx);
                                            if before == 0 && phase == 1 {
                                                a.goto(Route::Home);
                                                a.goto(Route::Plot);
                                                a.plot_workspace.smoke_csv_dialog_after_navigation(tab,window,cx);
                                            }
                                            done
                                        });
                                        window.refresh();
                                        window.draw(cx).clear(cx);
                                        done
                                    }).expect("CSV options dialog"));
                                    if done {break;}
                                    assert!(Instant::now()<deadline,"CSV options timeout");
                                }
                                eprintln!("JANUS_CSV_DIALOG_OK");
                            }
                            eprintln!("JANUS_CSV_OK tabs={tabs} rows={rows} columns={columns}");
                        }
                    }
                    cx.update(|cx| {
                        assert!(!app.read(cx).is_mock());
                        for route in [Route::Home, Route::Protocols, Route::Tools, Route::Plot, Route::Uart, Route::Ble, Route::Mqtt, Route::Tcp] {
                            app.update(cx, |model, cx| { model.goto(route); cx.notify(); });
                            handle.update(cx, |_,window,cx| {
                                window.refresh();
                                window.draw(cx).clear(cx);
                            }).expect("draw hardware page");
                            eprintln!("JANUS_HARDWARE_VIEW {route:?}");
                        }
                        app.update(cx, |model,cx| model.connect_network(Route::Tcp,true,cx));
                    });
                    let deadline=Instant::now()+Duration::from_secs(10);
                    let mut sent=false;
                    loop {
                        cx.background_executor().timer(Duration::from_millis(25)).await;
                        let done=cx.update(|cx| {
                            handle.update(cx,|_,window,cx|{
                                window.refresh();
                                window.draw(cx).clear(cx);
                                app.update(cx,|model,cx|model.check_echo(&mut sent,window,cx))
                            }).expect("live echo view")
                        });
                        if done { break; }
                        assert!(Instant::now()<deadline,"TCP echo timed out");
                    }
                    cx.update(|cx| {
                        eprintln!("JANUS_HARDWARE_OK eight views and TCP echo");
                        cx.quit();
                    });
                    return;
                }
                if let Some(id) = parity {
                    let ok = cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            let ready = app.update(cx, |model, cx| {
                                if let Some((language, mode)) = variant {
                                    model.set_language_choice(language, cx);
                                    model.set_theme_mode(mode, cx);
                                }
                                state::parity::stage(model, &id, window, cx)
                            });
                            window.refresh();
                            let size = window.viewport_size();
                            eprintln!("JANUS_PARITY ready={ready} scene={id} width={} height={} dpi_scale={}",
                                f32::from(size.width), f32::from(size.height), window.scale_factor());
                            ready
                        }).expect("parity fixture window")
                    });
                    if !ok {
                        std::process::exit(2);
                    }
                }
                if automation_smoke {
                    cx.update(|cx| {
                        assert!(app.read(cx).is_mock());
                        handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| {
                                model.layout_probe = Some(state::layout::LayoutProbe::new(width, height));
                                if let Some((language, mode)) = variant {
                                    model.set_language_choice(language, cx);
                                    model.set_theme_mode(mode, cx);
                                }
                                model.goto(Route::Tools);
                            });
                            let mut tab = None;
                            for section in [0, 1, 2, 3, 0] {
                                app.update(cx, |model, cx| {
                                    model.toolbox.smoke_automation(section, window, cx);
                                    let tabs = model.tabs();
                                    assert_eq!(tabs.items.len(), 1, "only one automatic workspace tab");
                                    let current = tabs.selected.expect("automation tab is active");
                                    assert_eq!(*tab.get_or_insert(current), current, "refocus existing tab");
                                });
                                window.refresh();
                                window.draw(cx).clear(cx);
                            }
                        }).expect("hidden automation workspace");
                    });
                    Box::pin(session_windows::smoke_automation_tab(&app, handle, cx)).await;
                    cx.update(|cx| {
                        eprintln!("JANUS_AUTOMATION_UI_OK periodic library reply one_tab tearoff redock");
                        cx.quit();
                    });
                    return;
                }
                if ota_smoke {
                    cx.update(|cx| {
                        assert!(app.read(cx).is_mock());
                        app.update(cx, |model, _| {
                            model.layout_probe = Some(state::layout::LayoutProbe::new(width, height));
                        });
                        handle.update(cx, |_, window, cx| {
                            if let Some((language, mode)) = variant {
                                app.update(cx, |model, cx| {
                                    model.set_language_choice(language, cx);
                                    model.set_theme_mode(mode, cx);
                                });
                            }
                                for (scene, expected) in [("tools-ota-smp","SMP / MCUmgr upgrade"),("tools-ota-goodix","Goodix upgrade")] {
                                    app.update(cx,|model,cx|{
                                        model.goto(Route::Tools);
                                        assert!(model.toolbox.stage_scene(scene,window,cx));
                                        assert_eq!(model.toolbox.tab_status(true,true),expected);
                                    });
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                }
                                app.update(cx,|model,cx|{
                                    let tabs = model.tabs();
                                    assert_eq!(tabs.items.len(), 2, "a tab per OTA tool");
                                    let smp = tabs.items[0].0;
                                    let goodix = tabs.items[1].0;
                                    assert_eq!(tabs.selected, Some(goodix));
                                    model.select_tab(Some(smp));
                                    assert_eq!(model.toolbox.tab_status(true, true), "SMP / MCUmgr upgrade");
                                    model.select_tab(None);
                                    assert_eq!(model.tabs().selected, None, "pinned tool catalog");
                                    assert!(model.toolbox.stage_scene("tools-ota-smp",window,cx));
                                    assert_eq!(model.tabs().items.len(), 2, "no duplicates");
                                    model.select_tab(Some(goodix));
                                });
                                window.refresh();
                                window.draw(cx).clear(cx);
                                eprintln!("JANUS_OTA_PAGES_OK smp goodix");
                        }).expect("hidden OTA pages");
                    });
                    Box::pin(session_windows::smoke_tools(&app, handle, cx)).await;
                    cx.update(|cx| cx.quit());
                    return;
                }
                if smoke {
                    #[cfg(windows)]
                    if std::env::var("JANUS_SMOKE_AX").as_deref() == Ok("1") {
                        state::ax_smoke::activate();
                        cx.background_executor().timer(Duration::from_millis(250)).await;
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| {
                                window.draw(cx).clear(cx);
                                assert!(window.is_a11y_active(), "Windows UIA activation failed");
                                eprintln!("JANUS_AX active");
                            }).expect("hidden Windows UIA window");
                        });
                    }
                    let draws = cx.update(|cx| {
                        assert!(app.read(cx).is_mock());
                        if let Some((language, mode)) = variant {
                            app.update(cx, |model, cx| {
                                model.set_language_choice(language, cx);
                                model.set_theme_mode(mode, cx);
                            });
                            eprintln!("JANUS_SMOKE_VARIANT {} {mode:?}", locale_id(language));
                        }
                        let probe=state::layout::LayoutProbe::new(width,height);
                        app.update(cx,|m,_|m.layout_probe=Some(probe.clone()));
                        if focused_smoke {
                            handle.update(cx, |_, window, cx| {
                                state::keyboard_smoke::search_header(&app, window, cx);
                                pages::connect::DeviceWorkspace::smoke_toolbar(&app, window, cx);
                            }).expect("hidden terminal toolbar");
                            return 0;
                        }
                        handle.update(cx,|_,window,cx|state::keyboard_smoke::initial_search(&app,window,cx)).expect("initial search");
                        let mut draws = 0;
                        for compact in [false, true] {
                            for route in Route::ALL {
                                app.update(cx, |model, cx| {
                                    model.rail.compact = compact;
                                    model.goto(route);
                                    if route.is_device() {
                                        model.devices_ui.select_tab(route.key(), None);
                                    }
                                    if route == Route::Settings {
                                        model.preferences.smoke_select_category(0);
                                    }
                                    cx.notify();
                                });
                                handle.update(cx, |_, window, cx| {
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                    probe.report(window,route,compact,app.read(cx).rail.width());
                                }).expect("draw hidden Mock route");
                                draws += 1;
                                eprintln!("JANUS_SMOKE_ROUTE {route:?} compact={compact} entry");
                                if route.is_device() {
                                    handle.update(cx, |_, window, cx| {
                                        app.update(cx, |model, cx| {
                                            assert!(model.devices_ui.smoke_open_session(route.key(), window, cx));
                                            cx.notify();
                                        });
                                        window.refresh();
                                        window.draw(cx).clear(cx);
                                        app.update(cx, |model, cx| {
                                            model.devices_ui.open_record_panel(route.key());
                                            cx.notify();
                                        });
                                        window.refresh();
                                        window.draw(cx).clear(cx);
                                    }).expect("draw hidden Mock device session and record panel");
                                    draws += 2;
                                    eprintln!("JANUS_SMOKE_ROUTE {route:?} compact={compact} session");
                                    eprintln!("JANUS_SMOKE_ROUTE {route:?} compact={compact} recorder");
                                }
                                if route == Route::Protocols {
                                    app.update(cx, |model, cx| {
                                        assert!(model.protocol_panel.smoke_protocol());
                                        cx.notify();
                                    });
                                    handle.update(cx, |_, window, cx| {
                                        window.refresh();
                                        window.draw(cx).clear(cx);
                                    }).expect("draw decoded and rolled-back mock protocol route");
                                    draws += 1;
                                    eprintln!("JANUS_SMOKE_ROUTE Protocols compact={compact} binding");
                                }
                                if route == Route::Plot {
                                    let ids = app.update(cx, |model, _| model.plot_workspace.smoke_documents());
                                    for id in ids {
                                        app.update(cx, |model, cx| {
                                            model.plot_workspace.select_tab(id);
                                            cx.notify();
                                        });
                                        handle.update(cx, |_, window, cx| {
                                            window.refresh();
                                            window.draw(cx).clear(cx);
                                        }).expect("draw hidden Mock plotting document");
                                        draws += 1;
                                        eprintln!("JANUS_SMOKE_ROUTE Plot compact={compact} document={id}");
                                    }
                                    app.update(cx, |model, cx| {
                                        model.plot_workspace.select_tab(0);
                                        cx.notify();
                                    });
                                }
                                if route == Route::Tools {
                                    for index in 0..12 {
                                        handle.update(cx, |_, window, cx| {
                                            app.update(cx, |model, cx| {
                                                assert!(model.toolbox.smoke_select_tool(index, window, cx));
                                                cx.notify();
                                            });
                                            window.refresh();
                                            window.draw(cx).clear(cx);
                                        }).expect("draw hidden Mock toolbox detail");
                                        draws += 1;
                                        eprintln!("JANUS_SMOKE_ROUTE Tools compact={compact} tool={index}");
                                    }
                                }
                                if route == Route::Settings {
                                    for index in 1..pages::settings::Preferences::CATEGORY_COUNT {
                                        app.update(cx, |model, cx| {
                                            assert!(model.preferences.smoke_select_category(index));
                                            cx.notify();
                                        });
                                        handle.update(cx, |_, window, cx| {
                                            window.refresh();
                                            window.draw(cx).clear(cx);
                                        }).expect("draw hidden Mock settings category");
                                        draws += 1;
                                        eprintln!("JANUS_SMOKE_ROUTE Settings compact={compact} category={index}");
                                    }
                                }
                            }
                        }
                        // Both rail layouts: entry routes, four device sessions and
                        // record panels, one protocol binding, three plot documents,
                        // twelve tool pages, and every non-entry settings category.
                        let expected_per_layout = Route::ALL.len()
                            + 4 * 2 + 1 + 3 + 12
                            + (pages::settings::Preferences::CATEGORY_COUNT - 1);
                        assert_eq!(draws, 2 * expected_per_layout);
                        handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| model.smoke_repeat_navigation(window, cx));
                        }).expect("repeat continues across navigation");
                        eprintln!("JANUS_REPEAT_NAVIGATION_OK");
                        handle.update(cx,|_,window,cx|state::keyboard_smoke::exercise(&app,window,cx)).expect("hidden keyboard exercises");
                        draws
                    });
                    // Deferred edit events run between separate application updates.
                    for verify in [false, true] {
                        cx.update(|cx| {
                            handle.update(cx, |_, window, cx| {
                                pages::connect::DeviceWorkspace::smoke_hex_input(&app, window, cx, verify);
                            }).expect("hidden hex editor");
                        });
                    }
                    // Measure a freshly switched VT100 screen, then allow
                    // its real deferred viewport callback to run before checking the grid.
                    let vt100_tx = cx.update(|cx| handle.update(cx, |_, window, cx| {
                        pages::connect::DeviceWorkspace::smoke_terminal_resize(&app, window, cx, None)
                    }).expect("measure native VT100 viewport"));
                    cx.update(|cx| handle.update(cx, |_, window, cx| {
                        pages::connect::DeviceWorkspace::smoke_terminal_resize(&app, window, cx, Some(vt100_tx));
                    }).expect("verify native VT100 viewport"));
                    cx.update(|cx| handle.update(cx, |_, window, cx| {
                        pages::connect::DeviceWorkspace::smoke_device_sidebar(&app, window, cx);
                    }).expect("real window device sidebar test"));
                    for phase in 0..=2 {
                        cx.update(|cx| handle.update(cx, |_, window, cx| {
                            pages::connect::DeviceWorkspace::smoke_sidebar_ending(&app, window, cx, phase);
                        }).expect("real window sidebar ending Select test"));
                    }
                    Box::pin(session_windows::smoke(&app, handle, cx)).await;
                    // Open two native plot windows without touching devices or external files.
                    let mut detached = Vec::new();
                    for index in [0, 2] {
                        let tab = cx.update(|cx| {
                            handle.update(cx, |_, window, cx| {
                                JanusApp::smoke_begin_plot_drag(&app, window, cx, index)
                            }).expect("drag plot tab")
                        });
                        let deadline = Instant::now() + Duration::from_secs(4);
                        let child = loop {
                            if let Some(child) = cx.update(|cx| app.read(cx).smoke_plot_child(tab)) {
                                break child;
                            }
                            assert!(Instant::now() < deadline, "detached plot window did not appear");
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        };
                        // Windows creates the hidden HWND with CW_USEDEFAULT. Apply its
                        // client size before replaying pointer events in that window.
                        cx.update(|cx| {
                            child.update(cx, |_, window, _| {
                                if window.viewport_size().width <= px(0.) {
                                    window.resize(size(px(760.), px(500.)));
                                }
                            }).expect("size hidden plot window");
                        });
                        while !cx.update(|cx| {
                            child.update(cx, |_, window, _| {
                                let viewport = window.viewport_size();
                                viewport.width > px(0.) && viewport.height > px(0.)
                            }).unwrap_or(false)
                        }) {
                            assert!(Instant::now() < deadline, "hidden plot window needs a real viewport");
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                        cx.update(|cx| {
                            child.update(cx, |_, window, cx| {
                                components::title_bar::smoke_child_caption(window, cx);
                            }).expect("measure detached plot titlebar");
                        });
                        detached.push((tab, child));
                    }
                    assert_ne!(detached[0].1.window_id(), detached[1].1.window_id());
                    // A text input emits a deferred event; the next update must observe it
                    // in the child before starting the asynchronous cache reload.
                    let mut revision = 0;
                    for phase in 0..=2 {
                        let deadline = Instant::now() + Duration::from_secs(4);
                        loop {
                            let (tab, child) = detached[0];
                            let done = cx.update(|cx| child.update(cx, |_, window, cx| {
                                if phase == 0 {
                                    window.refresh();
                                    window.draw(cx).clear(cx);
                                }
                                JanusApp::smoke_detached_csv_step(&app, window, cx, tab, phase, &mut revision)
                            }).expect("detached CSV configuration"));
                            if done {
                                break;
                            }
                            assert!(Instant::now() < deadline, "detached CSV reload timed out");
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                    }
                    eprintln!("JANUS_PLOT_CSV_RELOAD_OK detached_input_and_cached_reload=true");
                    let (zoom_tab, zoom_window) = detached[0];
                    let zoom_state = |cx: &mut App| app.read(cx).plot_workspace.smoke_zoom_state(zoom_tab);
                    let (extent, base, history) = cx.update(zoom_state);
                    for control in [false, true] {
                        cx.update(|cx| zoom_window.update(cx, |_, win, cx| {
                            plot_smoke::zoom_wheel(win, cx, control);
                        }).expect("native wheel dispatch"));
                        if !control {
                            assert_eq!(cx.update(zoom_state), (extent, base, history), "ordinary wheel must not change chart X");
                        }
                    }
                    let (_, zoomed, history_zoomed) = cx.update(zoom_state);
                    assert!(zoomed.1 - zoomed.0 < base.1 - base.0);
                    assert_eq!(history_zoomed, history + 1);
                    let fraction = ((zoomed.1 - extent.0) as f64 / (extent.1 - extent.0) as f64) as f32;
                    let position = cx.update(|cx| zoom_window.update(cx, |_, win, cx| {
                        plot_smoke::zoom_drag_edge(win, cx, fraction)
                    }).expect("overview right-edge drag"));
                    assert_eq!(cx.update(zoom_state), (extent, zoomed, history_zoomed), "overview preview must not commit");
                    cx.update(|cx| zoom_window.update(cx, |_, win, cx| {
                        plot_smoke::zoom_release(win, cx, position);
                    }).expect("overview right-edge release"));
                    let (_, resized, history_resized) = cx.update(zoom_state);
                    assert_eq!(resized.0, zoomed.0);
                    assert!(resized.1 < zoomed.1);
                    assert_eq!(history_resized, history_zoomed + 1);
                    eprintln!("JANUS_PLOT_ZOOM_OK ordinary_scroll=true modifier_zoom=true preview_only=true edge_commits_once=true");
                    let show_analysis = |cx: &mut App, enabled| {
                        app.update(cx, |model, cx| {
                            model.plot_workspace.smoke_set_analysis(zoom_tab, enabled);
                            cx.notify();
                        });
                    };
                    let offset_value = |cx: &mut App| app.read(cx).plot_workspace.smoke_offset_value(zoom_tab);
                    cx.update(|cx| show_analysis(cx, true));
                    let original = cx.update(offset_value);
                    let viewport = cx.update(zoom_state);
                    for delta in [-1., 1.] {
                        cx.update(|cx| zoom_window.update(cx, |_, win, cx| {
                            plot_smoke::offset_scroll(win, cx, delta);
                        }).expect("native offset wheel"));
                        assert_eq!(cx.update(zoom_state), viewport, "offset wheel must not zoom");
                        let value = cx.update(offset_value);
                        if delta < 0. { assert!(value < original); } else { assert_eq!(value, original); }
                    }
                    cx.update(|cx| show_analysis(cx, false));
                    eprintln!("JANUS_PLOT_OFFSET_WHEEL_OK scoped=true wheel_down_decreases=true wheel_up_increases=true");
                    use plot_smoke::Control;
                    let state = |model: &JanusApp| [0usize, 1].map(|i| model.plot_workspace.smoke_plot_state(detached[i].0));
                    let mut expected = cx.update(|cx| state(app.read(cx)));
                    assert!(!expected[0].0, "CSV must start without an empty chart");
                    for (index, control) in [(0, Control::Link), (0, Control::Add), (1, Control::Pause)] {
                        cx.update(|cx| detached[index].1.update(cx, |_, window, cx| {
                            plot_smoke::click(window, cx, control);
                        }).expect("detached plot control"));
                        match control {
                            Control::Link => expected[0].1 = !expected[0].1,
                            Control::Add => expected[0].0 = true,
                            Control::Pause => expected[1].2 = !expected[1].2,
                        }
                        assert_eq!(cx.update(|cx| state(app.read(cx))), expected, "isolated detached {control:?}");
                    }
                    for &(tab, child) in &detached {
                        cx.update(|cx| child.update(cx, |_, window, _| window.remove_window()).expect("close detached plot window"));
                        let deadline = Instant::now() + Duration::from_secs(4);
                        while !cx.update(|cx| app.read(cx).smoke_plot_docked(tab)) {
                            assert!(Instant::now() < deadline, "closed plot tab must return to main window");
                            cx.background_executor().timer(Duration::from_millis(20)).await;
                        }
                    }
                    assert_eq!(cx.update(|cx| state(app.read(cx))), expected, "redock must preserve edits");
                    eprintln!("JANUS_PLOT_TEAR_OFF_OK csv_and_live_returned=true linked_inline_chart_pause=true");
                    // The actual Dashboard snapshot path must round-trip the
                    // same immutable chart payload, not just an ordinary CSV.
                    let snapshot_tab = cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| model.smoke_detach_dashboard_snapshot(window, cx))
                        }).expect("detach Dashboard snapshot")
                    });
                    let payload = |cx: &mut App| app.read(cx).smoke_dashboard_snapshot(snapshot_tab);
                    let viewport = |cx: &mut App| app.read(cx).smoke_dashboard_snapshot_view(snapshot_tab);
                    let original = cx.update(payload).expect("snapshot payload");
                    let initial = cx.update(viewport);
                    assert!(initial.1.is_some());
                    let deadline = Instant::now() + Duration::from_secs(4);
                    let snapshot_child = loop {
                        if let Some(child) = cx.update(|cx| app.read(cx).smoke_plot_child(snapshot_tab)) {
                            break child;
                        }
                        assert!(Instant::now() < deadline, "detached snapshot did not appear");
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                    };
                    cx.update(|cx| {
                        snapshot_child.update(cx, |_, window, _| {
                            if window.viewport_size().width <= px(0.) {
                                window.resize(size(px(760.), px(500.)));
                            }
                        }).expect("size hidden snapshot window");
                    });
                    while !cx.update(|cx| {
                        snapshot_child.update(cx, |_, window, _| {
                            let size = window.viewport_size();
                            size.width > px(0.) && size.height > px(0.)
                        }).unwrap_or(false)
                    }) {
                        assert!(Instant::now() < deadline, "snapshot viewport timed out");
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                    }
                    assert_eq!(cx.update(payload).as_ref(), Some(&original));
                    assert_eq!(cx.update(viewport), initial);
                    // Search targets the existing child, not the primary tab or
                    // a second document/source.
                    cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| {
                                model.goto(Route::Home);
                                model.smoke_search_for_tab(Route::Plot, snapshot_tab as u64, window, cx);
                            });
                        }).expect("search detached snapshot");
                    });
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                    assert_eq!(cx.update(|cx| app.read(cx).route), Route::Home);
                    assert_eq!(cx.update(|cx| app.read(cx).plot_search_window(snapshot_tab as u64)), Some(snapshot_child));
                    cx.update(|cx| {
                        snapshot_child.update(cx, |_, window, cx| {
                            plot_smoke::zoom_wheel(window, cx, true);
                        }).expect("snapshot wheel");
                    });
                    let zoomed = cx.update(viewport);
                    assert!(zoomed.0.1 - zoomed.0.0 < initial.0.1 - initial.0.0);
                    assert_eq!(zoomed.3, initial.3 + 1);
                    assert_eq!(cx.update(payload).as_ref(), Some(&original));
                    // Close while a genuine native overview gesture is only a
                    // preview. The gesture must not commit in the redocked tab.
                    let fraction = ((zoomed.0.1 - initial.0.0) as f64
                        / (initial.0.1 - initial.0.0) as f64) as f32;
                    cx.update(|cx| {
                        snapshot_child.update(cx, |_, window, cx| {
                            plot_smoke::zoom_drag_edge(window, cx, fraction);
                        }).expect("snapshot preview gesture");
                    });
                    assert_eq!(cx.update(viewport), zoomed);
                    let old_window = snapshot_child.window_id();
                    cx.update(|cx| {
                        snapshot_child.update(cx, |_, window, _| window.remove_window())
                            .expect("redock Dashboard snapshot");
                    });
                    let deadline = Instant::now() + Duration::from_secs(4);
                    while !cx.update(|cx| app.read(cx).smoke_plot_docked(snapshot_tab)) {
                        assert!(Instant::now() < deadline, "snapshot did not redock");
                        cx.background_executor().timer(Duration::from_millis(20)).await;
                    }
                    cx.update(|cx| {
                        app.update(cx, |model, cx| model.smoke_closed_snapshot_callback(old_window, cx));
                    });
                    assert_eq!(cx.update(viewport), zoomed);
                    assert_eq!(cx.update(payload).as_ref(), Some(&original));
                    cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| {
                                model.goto(Route::Home);
                                model.smoke_search_for_tab(Route::Plot, snapshot_tab as u64, window, cx);
                            });
                        }).expect("search redocked snapshot");
                    });
                    cx.background_executor().timer(Duration::from_millis(20)).await;
                    assert!(cx.update(|cx| app.read(cx).smoke_plot_docked(snapshot_tab)));
                    cx.update(|cx| {
                        app.update(cx, |model, cx| {
                            model.plot_workspace.close_tab(snapshot_tab);
                            assert!(model.smoke_dashboard_snapshot(snapshot_tab).is_none());
                            assert!(!model.smoke_plot_search_hit(snapshot_tab as u64));
                            cx.notify();
                        });
                    });
                    eprintln!("JANUS_DASHBOARD_SNAPSHOT_TEAR_OFF_OK search_exact=true immutable_payload=true late_gesture_rejected=true close_removed=true");
                    Box::pin(help::smoke(&app, handle, cx)).await;
                    if focused_smoke {
                        cx.update(|cx| {
                            eprintln!("JANUS_PLOT_TERMINAL_SMOKE_OK");
                            cx.quit();
                        });
                        return;
                    }
                    // A dismissal emits a deferred GPUI event: finish each update
                    // before probing focus or sending the following keystroke.
                    for route in [Route::Settings, Route::Protocols] {
                        for step in 0..=state::keyboard_smoke::CHOICE_KEYS.len() {
                            cx.update(|cx| {
                                handle.update(cx, |_, window, cx| {
                                    state::keyboard_smoke::choices(&app, window, cx, route, step)
                                }).expect("hidden form choices");
                            });
                        }
                    }
                    cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| {
                                assert!(model.is_mock());
                                model.goto(Route::Settings);
                                model.preferences.smoke_component_transparency_prepare();
                                cx.notify();
                            });
                            window.refresh();
                            window.draw(cx).clear(cx);
                        }).expect("render native transparency slider");
                    });
                    // Like a real gesture on a rendered frame, emit only after
                    // GPUI activates the newly registered subscription.
                    cx.background_executor().timer(Duration::from_millis(30)).await;
                    cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            let slider = app.read(cx).preferences.smoke_component_transparency_slider();
                            // Use the same step path as keyboard/accessibility interaction.
                            // set_value only synchronizes state; it never emits Change.
                            slider.update(cx, |model, cx| model.step_thumb(false, 65.0, window, cx));
                        }).expect("native transparency slider change");
                    });
                    // Allow the actual deferred GPUI Change event to reach the model.
                    cx.background_executor().timer(Duration::from_millis(30)).await;
                    cx.update(|cx| {
                        handle.update(cx, |_, window, cx| {
                            app.update(cx, |model, cx| {
                                model.preferences.smoke_component_transparency_verify();
                                cx.notify();
                            });
                            window.refresh();
                            window.draw(cx).clear(cx);
                        }).expect("native transparency preview and apply");
                        eprintln!("JANUS_COMPONENT_TRANSPARENCY_OK slider=65 applied=true mock-only");
                    });
                    cx.update(|cx| {
                        eprintln!("JANUS_SMOKE_OK {draws} native Mock views (hidden)");
                        cx.quit();
                    });
                }
            })
            .detach();
            if !smoke && !live_smoke && !protocol_tearoff {
                cx.activate(true);
            }
        };

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            theme::init(cx);
            cx.on_window_closed(|cx, window_id| {
                theme::glass::close_window(window_id);
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();

            // Only deterministic Mock fixtures may bypass interactive acceptance.
            // Hardware smoke/probe entry points obey the same gate as normal use.
            if is_isolated_fixture(mode, fixture_mode) || privacy::accepted() {
                launch(cx, None);
            } else {
                privacy::open(cx, main_options(cx), move |cx, handle, gate| {
                    launch(cx, Some((handle, gate)))
                });
            }
        });
    drop(runtime_log);
}

#[cfg(test)]
pub mod tests {
    use super::{
        ServiceMode, accepts_plot_sample, fixture_driver_allowed, is_isolated_fixture, startup_mode,
    };

    #[test]
    fn privacy_bypass_requires_a_confirmed_mock_fixture() {
        assert!(is_isolated_fixture(ServiceMode::Mock, true));
        assert!(!is_isolated_fixture(ServiceMode::Mock, false));
        assert!(!is_isolated_fixture(ServiceMode::Hardware, true));
        assert!(!is_isolated_fixture(ServiceMode::Hardware, false));
    }

    #[test]
    fn fixture_driver_requires_exact_opt_in_and_never_uses_hardware() {
        use std::ffi::{OsStr, OsString};
        let decide =
            |args: &[&str], transport: Option<&str>, backend: Option<&str>, enabled, material| {
                let args: Vec<_> = args.iter().map(OsString::from).collect();
                fixture_driver_allowed(
                    &args,
                    transport.map(OsStr::new),
                    backend.map(OsStr::new),
                    enabled,
                    material,
                )
            };
        assert_eq!(decide(&[], None, None, false, false), Ok(false));
        let args = ["--fixture-driver"];
        assert_eq!(
            decide(&args, Some("stdin"), Some("mock"), true, false),
            Ok(true)
        );
        for (args, transport, backend, enabled, material) in [
            (&[][..], Some("stdin"), Some("mock"), true, false),
            (&args, Some("stdin"), Some("mock"), false, false),
            (&args, Some("stdin"), Some("mock"), true, true),
            (&args, None, Some("mock"), true, false),
            (&args, Some("socket:test"), Some("mock"), true, false),
            (&args, Some("stdin"), None, true, false),
            (&args, Some("stdin"), Some("hardware"), true, false),
            (
                &["--fixture-driver", "--smoke-hardware"],
                Some("stdin"),
                Some("mock"),
                true,
                false,
            ),
        ] {
            assert!(decide(args, transport, backend, enabled, material).is_err());
        }
    }
    #[test]
    fn system_theme_resolves_without_changing_explicit_choices() {
        use super::{ThemeMode, WindowAppearance, resolve_theme, theme_for_appearance};
        let dark = theme_for_appearance(WindowAppearance::VibrantDark);
        assert_eq!(resolve_theme(ThemeMode::System, dark), ThemeMode::Dark);
        assert_eq!(resolve_theme(ThemeMode::Light, dark), ThemeMode::Light);
        let light = theme_for_appearance(WindowAppearance::Light);
        assert_eq!(resolve_theme(ThemeMode::System, light), ThemeMode::Light);
        assert_eq!(resolve_theme(ThemeMode::Dark, light), ThemeMode::Dark);
    }

    #[test]
    fn smoke_variants_are_explicit_and_reject_unknown_values() {
        use super::{Language, ThemeMode, smoke_variant};
        assert_eq!(smoke_variant(None), Ok(None));
        assert_eq!(
            smoke_variant(Some("en-dark")),
            Ok(Some((Language::English, ThemeMode::Dark)))
        );
        assert_eq!(
            smoke_variant(Some("zh-light")),
            Ok(Some((Language::SimplifiedChinese, ThemeMode::Light)))
        );
        assert!(smoke_variant(Some("auto")).is_err());
    }

    #[test]
    fn smoke_requires_explicit_mock() {
        assert_eq!(startup_mode(Some("mock"), true), Ok(ServiceMode::Mock));
        assert!(startup_mode(Some("hardware"), true).is_err());
        assert_eq!(
            startup_mode(Some("hardware"), false),
            Ok(ServiceMode::Hardware)
        );
        assert!(startup_mode(None, true).is_err());
        for inherited in [Some("unknown"), None, Some("mock")] {
            assert_eq!(startup_mode(inherited, false), Ok(ServiceMode::Hardware));
        }
    }

    #[test]
    fn cleared_plot_generation_rejects_queued_old_samples() {
        assert!(!accepts_plot_sample(false, 0, 1));
        assert!(accepts_plot_sample(false, 1, 1));
        assert!(!accepts_plot_sample(true, 1, 1));
    }
}
