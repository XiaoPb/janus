//! Start selected real-window Mock fixtures for screenshot comparisons.
//! Unsupported IDs fail rather than silently showing a nearby scene.

use crate::{JanusApp, Route};
use gpui_kit::{Context, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fixture {
    Home(bool),
    Entry(Route),
    Device(Route),
    Plot,
    Protocol,
    Tool,
    Setting(usize),
}

fn fixture(id: &str) -> Option<Fixture> {
    use Fixture::*;
    use Route::{Ble, Mqtt, Settings, Tcp, Tools, Uart};
    Some(match id {
        "home" | "home-new" => Home(false),
        "home-compact" => Home(true),
        id if crate::pages::plot::PlotWorkspace::supports_scene(id) => Fixture::Plot,
        id if crate::pages::protocols::ProtocolPanel::supports_scene(id) => Fixture::Protocol,
        "tools" => Entry(Tools),
        "settings" => Entry(Settings),
        id if crate::pages::connect::DeviceWorkspace::supports_scene(id) => {
            Device(match id.split('-').next()? {
                "uart" => Uart,
                "ble" => Ble,
                "tcp" => Tcp,
                "mqtt" => Mqtt,
                _ => return None,
            })
        }
        "tools-hex" | "tools-crc" | "tools-baud" | "tools-timer" | "tools-codec"
        | "tools-record" | "tools-queue" | "tools-ota" | "tools-factory" | "tools-loopback"
        | "tools-batch" | "tools-device" => Tool,
        "settings-language" => Setting(1),
        "settings-terminal" => Setting(2),
        "settings-serial" => Setting(3),
        "settings-plot" => Setting(4),
        "settings-data" => Setting(5),
        "settings-shortcuts" => Setting(6),
        "settings-about" => Setting(7),
        "settings-custom" => Setting(0),
        _ => return None,
    })
}

pub(crate) fn supported(id: &str) -> bool {
    fixture(id).is_some()
}

pub(crate) fn stage(
    app: &mut JanusApp,
    id: &str,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) -> bool {
    if !app.is_mock() || !supported(id) {
        return false;
    }
    let ready = match fixture(id).expect("known scenario") {
        Fixture::Home(compact) => {
            app.goto(Route::Home);
            app.rail.compact = compact;
            true
        }
        Fixture::Plot => {
            app.goto(Route::Plot);
            app.plot_workspace.stage_scene(id, window, cx)
        }
        Fixture::Protocol => {
            app.goto(Route::Protocols);
            app.protocol_panel.stage_scene(id, window, cx)
        }
        Fixture::Entry(route) => {
            app.goto(route);
            true
        }
        Fixture::Device(route) => {
            app.goto(route);
            app.devices_ui.stage_scene(id, window, cx)
        }
        Fixture::Tool => {
            app.goto(Route::Tools);
            app.toolbox.stage_scene(id, window, cx)
        }
        Fixture::Setting(_) => {
            app.goto(Route::Settings);
            app.preferences.stage_scene(id)
        }
    };
    cx.notify();
    ready
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn supports_only_exact_fixture_ids() {
        assert_eq!(fixture("home-compact"), Some(Fixture::Home(true)));
        assert_eq!(fixture("settings-about"), Some(Fixture::Setting(7)));
        assert_eq!(fixture("uart"), Some(Fixture::Device(Route::Uart)));
        assert_eq!(fixture("protocols-map"), Some(Fixture::Protocol));
        assert_eq!(fixture("settings-custom"), Some(Fixture::Setting(0)));
        assert!(supported("plot-failure"));
        assert!(!supported("plot-unknown"));
        assert!(!supported(""));
    }
}
