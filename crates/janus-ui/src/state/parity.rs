//! Start selected real-window Mock fixtures for screenshot comparisons.
//! Unsupported IDs fail rather than silently showing a nearby scene.

use crate::{JanusApp, Route};
use gpui_kit::{Context, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fixture {
    Home { compact: bool, recent: bool },
    Entry(Route),
    Device(Route),
    Plot,
    Protocol,
    Tool,
    RecordSessions,
    Setting(usize),
    Material(usize, bool, bool),
}

fn fixture(id: &str) -> Option<Fixture> {
    use Fixture::*;
    use Route::{Ble, Mqtt, Settings, Tcp, Tools, Uart};
    Some(match id {
        "home" => Home {
            compact: false,
            recent: true,
        },
        "home-new" => Home {
            compact: false,
            recent: false,
        },
        "home-compact" => Home {
            compact: true,
            recent: true,
        },
        id if crate::pages::plot::PlotWorkspace::supports_scene(id) => Fixture::Plot,
        id if crate::pages::protocols::ProtocolPanel::supports_scene(id) => Fixture::Protocol,
        "tools" => Entry(Tools),
        "tools-record-sessions" => RecordSessions,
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
        "settings-material-acrylic-legacy" => Material(2, false, true),
        _ => {
            let slug = id.strip_prefix("settings-material-")?;
            let name = slug.strip_suffix("-hc").unwrap_or(slug);
            let index = ["solid", "mica", "acrylic", "mica-alt", "glass"]
                .iter()
                .position(|&item| item == name)?;
            Material(index, slug != name, false)
        }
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
        Fixture::Home { compact, recent } => {
            // The returning-home fixture actually opens a synthetic UART
            // session, then navigates home. "home-new" stays untouched.
            let ready = if recent {
                app.goto(Route::Uart);
                let staged = app.devices_ui.stage_scene("uart", window, cx);
                let tabs = app.tabs();
                if let Some((_, name)) =
                    tabs.items.iter().find(|(id, _)| Some(*id) == tabs.selected)
                {
                    app.input.remember(Route::Uart, name);
                }
                staged && !app.input.recent.is_empty()
            } else {
                true
            };
            app.goto(Route::Home);
            app.rail.compact = compact;
            ready
        }
        Fixture::Plot => {
            if id == "plot-source"
                && !app
                    .protocol_panel
                    .stage_scene("protocols-bound", window, cx)
            {
                return false;
            }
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
        Fixture::RecordSessions => {
            // Opt-in only: COM3 and COM7 exercise selection within one route;
            // BLE exercises cross-route dispatch. No recorder is started.
            app.goto(Route::Tools);
            app.devices_ui.stage_scene("uart-second", window, cx)
                && app.devices_ui.smoke_open_session("ble", window, cx)
                && app.devices_ui.tabs("uart", app.language).len() == 2
                && app.devices_ui.tabs("ble", app.language).len() == 1
                && app.toolbox.stage_scene("tools-record", window, cx)
        }
        Fixture::Tool => {
            app.goto(Route::Tools);
            app.toolbox.stage_scene(id, window, cx)
        }
        Fixture::Material(index, high, legacy) => {
            app.goto(Route::Settings);
            let ready = app.preferences.stage_material(index, high, legacy);
            let view = cx.entity().downgrade();
            window.on_next_frame(move |window, cx| {
                let _ = view.update(cx, |model, _| {
                    let prefs = &model.preferences;
                    let values = prefs.appearance_for(model.route);
                    let resolution = prefs.backdrop.current(values.material, values.contrast);
                    let size = window.viewport_size();
                    eprintln!(
                        "JANUS_MATERIAL mode={:?} high={} native_acrylic={} width={} height={} dpi_scale={} {resolution:?}",
                        model.theme, values.contrast, values.native_acrylic, f32::from(size.width),
                        f32::from(size.height), window.scale_factor()
                    );
                });
            });
            ready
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
    fn material_matrix_matches_stable_picker_order() {
        for (index, material) in crate::theme::material::PICKER.iter().enumerate() {
            let slug = format!("{material:?}")
                .replace("Alt", "-alt")
                .to_ascii_lowercase();
            let id = format!("settings-material-{slug}");
            assert_eq!(fixture(&id), Some(Fixture::Material(index, false, false)));
            assert_eq!(
                fixture(&format!("{id}-hc")),
                Some(Fixture::Material(index, true, false))
            );
        }
        assert_eq!(
            fixture("settings-material-acrylic-legacy"),
            Some(Fixture::Material(2, false, true))
        );
        assert!(!supported("settings-material-mica-hc-hc"));
        assert!(!supported("settings-material-unknown"));
    }

    #[test]
    fn supports_only_exact_fixture_ids() {
        assert_eq!(
            fixture("home-compact"),
            Some(Fixture::Home {
                compact: true,
                recent: true
            }),
        );
        assert_eq!(
            fixture("home-new"),
            Some(Fixture::Home {
                compact: false,
                recent: false
            }),
        );
        assert_eq!(fixture("settings-about"), Some(Fixture::Setting(7)));
        assert_eq!(fixture("uart"), Some(Fixture::Device(Route::Uart)));
        assert_eq!(fixture("protocols-map"), Some(Fixture::Protocol));
        assert_eq!(fixture("settings-custom"), Some(Fixture::Setting(0)));
        assert!(supported("plot-failure"));
        assert_eq!(fixture("plot-channel-dropdown"), Some(Fixture::Plot));
        assert_eq!(fixture("tools-record"), Some(Fixture::Tool));
        assert_eq!(
            fixture("tools-record-sessions"),
            Some(Fixture::RecordSessions)
        );
        assert!(!supported("tools-record-sessions-extra"));
        assert!(!supported("plot-unknown"));
        assert!(!supported(""));
    }
    #[test]
    fn every_catalog_fixture_is_addressable_and_unique() {
        use std::collections::BTreeSet;
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/fixtures/r54-scenes.json")).unwrap();
        let entries = manifest["scenes"].as_array().unwrap();
        assert_eq!(entries.len(), 115);
        let mut unique = BTreeSet::new();
        for entry in entries {
            let id = entry["id"].as_str().unwrap();
            assert!(unique.insert(id), "duplicate audit scenario: {id}");
            assert!(supported(id), "missing exact audit scenario: {id}");
        }
    }
}
