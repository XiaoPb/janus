//! Start selected real-window Mock fixtures for screenshot comparisons.
//! Unsupported IDs fail rather than silently showing a nearby scene.

use crate::{JanusApp, Route};
use gpui_kit::{Context, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fixture {
    Home(bool),
    Entry(Route),
    Session(Route),
    Tool(usize),
    Setting(usize),
}

fn fixture(id: &str) -> Option<Fixture> {
    use Fixture::*;
    use Route::{Ble, Mqtt, Plot, Protocols, Settings, Tcp, Tools, Uart};
    Some(match id {
        "home" | "home-new" => Home(false),
        "home-compact" => Home(true),
        "uart-discover" => Entry(Uart),
        "ble-discover" => Entry(Ble),
        "tcp-new" => Entry(Tcp),
        "mqtt-new" => Entry(Mqtt),
        "plot-empty" => Entry(Plot),
        "protocols" => Entry(Protocols),
        "tools" => Entry(Tools),
        "settings" => Entry(Settings),
        "uart" => Session(Uart),
        "ble" => Session(Ble),
        "tcp" => Session(Tcp),
        "mqtt" => Session(Mqtt),
        "tools-hex" => Tool(0),
        "tools-crc" => Tool(1),
        "tools-baud" => Tool(2),
        "tools-timer" => Tool(3),
        "tools-codec" => Tool(4),
        "tools-record" => Tool(5),
        "tools-queue" => Tool(6),
        "tools-ota" => Tool(7),
        "tools-factory" => Tool(8),
        "tools-loopback" => Tool(9),
        "tools-batch" => Tool(10),
        "settings-language" => Setting(1),
        "settings-terminal" => Setting(2),
        "settings-serial" => Setting(3),
        "settings-plot" => Setting(4),
        "settings-data" => Setting(5),
        "settings-shortcuts" => Setting(6),
        "settings-about" => Setting(7),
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
        Fixture::Entry(route) => {
            app.goto(route);
            true
        }
        Fixture::Session(route) => {
            app.goto(route);
            app.devices_ui.smoke_open_session(route.key(), window, cx)
        }
        Fixture::Tool(index) => {
            app.goto(Route::Tools);
            app.toolbox.smoke_select_tool(index, window, cx)
        }
        Fixture::Setting(index) => {
            app.goto(Route::Settings);
            app.preferences.smoke_select_category(index)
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
        assert_eq!(fixture("uart"), Some(Fixture::Session(Route::Uart)));
        assert!(!supported("plot-failure"));
        assert!(!supported(""));
    }
}
