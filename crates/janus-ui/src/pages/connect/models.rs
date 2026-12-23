//! Pure state and formatting helpers for the connect page.
//!
//! Everything here is plain Rust so the page can be unit tested without a
//! window: frame formatting, the baud/data-bit/stop-bit option tables, and the
//! port status the row badges render.

use janus_services::{ConnectParams, Parity};

/// UART clock rates offered by the frame form, slowest first.
pub const BAUD_RATES: [u32; 11] = [
    1_200, 2_400, 4_800, 9_600, 19_200, 38_400, 57_600, 115_200, 230_400, 460_800, 921_600,
];

/// Data widths offered by the frame form.
pub const DATA_BIT_OPTIONS: [u8; 4] = [5, 6, 7, 8];

/// Stop-bit counts offered by the frame form.
pub const STOP_BIT_OPTIONS: [u8; 2] = [1, 2];

/// Parity modes offered by the frame form, in display order.
pub const PARITY_OPTIONS: [Parity; 3] = [Parity::None, Parity::Even, Parity::Odd];

/// How a port row should be flagged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortStatus {
    /// The active device tab holds this port.
    ActiveConnected,
    /// Some other device tab holds this port.
    InUse,
    /// Free to connect.
    Available,
}

impl PortStatus {
    /// Resolves the status of `port_name` from the connected port list.
    ///
    /// `active_port` is the tab the page points at; when that tab is also in
    /// `connected_ports` the row is both selected and connected.
    pub fn resolve(port_name: &str, active_port: &str, connected_ports: &[String]) -> Self {
        let connected = connected_ports.iter().any(|port| port == port_name);
        match (connected, port_name == active_port) {
            (true, true) => Self::ActiveConnected,
            (true, false) => Self::InUse,
            (false, _) => Self::Available,
        }
    }

    /// Whether the row's action button should disconnect instead of connect.
    pub fn disconnect_action(self) -> bool {
        self == Self::ActiveConnected
    }
}

/// Whether the frame form is worth showing for this backend.
///
/// The mock backend ignores the frame, so the form would only be noise there.
pub fn shows_frame_form(mock: bool) -> bool {
    !mock
}

/// Index of `value` in `options`, defaulting to the last entry when unknown so
/// a stale or exotic parameter still lands on a selectable row.
pub fn index_of<T: PartialEq + Copy>(options: &[T], value: T) -> usize {
    options
        .iter()
        .position(|option| *option == value)
        .unwrap_or(options.len().saturating_sub(1))
}

/// Uppercase parity letter used by the `8N1` shorthand.
pub fn parity_letter(parity: Parity) -> &'static str {
    match parity {
        Parity::None => "N",
        Parity::Even => "E",
        Parity::Odd => "O",
    }
}

/// Localized parity name (`"None"`, `"无"`, ...).
pub fn parity_name(parity: Parity, locale: &str) -> String {
    match parity {
        Parity::None => rust_i18n::t!("parity_none", locale = locale).to_string(),
        Parity::Even => rust_i18n::t!("parity_even", locale = locale).to_string(),
        Parity::Odd => rust_i18n::t!("parity_odd", locale = locale).to_string(),
    }
}

/// The `8N1` shorthand for a frame, e.g. `8N1`, `7E2`.
pub fn frame_shorthand(params: &ConnectParams) -> String {
    format!(
        "{}{}{}",
        params.data_bits,
        parity_letter(params.parity),
        params.stop_bits
    )
}

/// A readable frame line: `115200 baud · 8N1`.
pub fn frame_summary(params: &ConnectParams, locale: &str) -> String {
    let framing = rust_i18n::t!(
        "frame_summary",
        locale = locale,
        baud = params.baud_rate,
        bits = params.data_bits,
        parity = parity_letter(params.parity),
        stop = params.stop_bits
    )
    .to_string();
    format!(
        "{framing} · {}",
        super::profiles::Profile::flow_label(params.flow_control, locale == "en")
    )
}

/// Secondary line for a port row: manufacturer and product when known.
pub fn port_subtitle(manufacturer: Option<&str>, product: Option<&str>, locale: &str) -> String {
    match (manufacturer, product) {
        (Some(manufacturer), Some(product)) => rust_i18n::t!(
            "port_row_subtitle_usb",
            locale = locale,
            manufacturer = manufacturer,
            product = product
        )
        .to_string(),
        (Some(manufacturer), None) => manufacturer.to_owned(),
        (None, Some(product)) => product.to_owned(),
        (None, None) => rust_i18n::t!("port_row_subtitle_unknown", locale = locale).to_string(),
    }
}

/// Localized label for a port status badge.
pub fn port_status_label(status: PortStatus, locale: &str) -> String {
    match status {
        PortStatus::ActiveConnected => {
            rust_i18n::t!("port_status_connected", locale = locale).to_string()
        }
        PortStatus::InUse => rust_i18n::t!("port_status_taken", locale = locale).to_string(),
        PortStatus::Available => {
            rust_i18n::t!("port_status_available", locale = locale).to_string()
        }
    }
}

/// Copies a remembered connection onto the current frame settings, keeping the
/// port the page is pointing at so applying a preset does not switch tabs.
pub fn apply_recent(current: &ConnectParams, recent: &ConnectParams) -> ConnectParams {
    ConnectParams {
        port_name: current.port_name.clone(),
        ..recent.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baud_rates_cover_the_documented_speed_ladder() {
        assert_eq!(BAUD_RATES.len(), 11);
        assert_eq!(BAUD_RATES[0], 1_200);
        assert_eq!(BAUD_RATES[7], 115_200);
        assert_eq!(BAUD_RATES[10], 921_600);
        assert!(BAUD_RATES.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn option_tables_match_the_supported_ranges() {
        assert_eq!(DATA_BIT_OPTIONS, [5, 6, 7, 8]);
        assert_eq!(STOP_BIT_OPTIONS, [1, 2]);
        assert_eq!(PARITY_OPTIONS, [Parity::None, Parity::Even, Parity::Odd]);
    }

    #[test]
    fn port_status_prefers_connected_over_availability() {
        let connected = vec!["COM2".to_owned()];

        assert_eq!(
            PortStatus::resolve("COM2", "COM2", &connected),
            PortStatus::ActiveConnected
        );
        assert_eq!(
            PortStatus::resolve("COM2", "COM1", &connected),
            PortStatus::InUse
        );
        assert_eq!(
            PortStatus::resolve("COM1", "COM1", &connected),
            PortStatus::Available
        );
        assert_eq!(
            PortStatus::resolve("COM1", "COM2", &connected),
            PortStatus::Available
        );
    }

    #[test]
    fn only_the_connected_active_port_offers_a_disconnect() {
        assert!(PortStatus::ActiveConnected.disconnect_action());
        assert!(!PortStatus::InUse.disconnect_action());
        assert!(!PortStatus::Available.disconnect_action());
    }

    #[test]
    fn the_frame_form_is_hidden_for_the_mock_backend() {
        assert!(shows_frame_form(false));
        assert!(!shows_frame_form(true));
    }

    #[test]
    fn index_of_falls_back_to_the_last_option() {
        assert_eq!(index_of(&BAUD_RATES, 115_200), 7);
        assert_eq!(index_of(&BAUD_RATES, 123), BAUD_RATES.len() - 1);
        assert_eq!(index_of(&DATA_BIT_OPTIONS, 7), 2);
        assert_eq!(index_of(&STOP_BIT_OPTIONS, 9), 1);
    }

    #[test]
    fn frame_shorthand_uses_the_n_e_o_letters() {
        let eight_n_one = ConnectParams::default();
        assert_eq!(frame_shorthand(&eight_n_one), "8N1");

        let seven_e_two = ConnectParams {
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            ..ConnectParams::default()
        };
        assert_eq!(frame_shorthand(&seven_e_two), "7E2");

        let five_o_one = ConnectParams {
            data_bits: 5,
            parity: Parity::Odd,
            ..ConnectParams::default()
        };
        assert_eq!(frame_shorthand(&five_o_one), "5O1");
    }

    #[test]
    fn parity_names_are_localized_and_distinct() {
        let english: Vec<String> = PARITY_OPTIONS
            .iter()
            .map(|parity| parity_name(*parity, "en"))
            .collect();
        let chinese: Vec<String> = PARITY_OPTIONS
            .iter()
            .map(|parity| parity_name(*parity, "zh-CN"))
            .collect();

        assert_eq!(english.len(), 3);
        assert!(english.iter().all(|name| !name.is_empty()));
        assert!(chinese.iter().all(|name| !name.is_empty()));
        assert_ne!(english, chinese);
    }

    #[test]
    fn port_subtitle_prefers_manufacturer_and_product() {
        assert_eq!(
            port_subtitle(Some("Janus Stub"), Some("Virtual Serial Device 1"), "en"),
            "Janus Stub · Virtual Serial Device 1"
        );
        assert_eq!(
            port_subtitle(Some("Silicon Labs"), None, "en"),
            "Silicon Labs"
        );
        assert_eq!(port_subtitle(None, Some("CP2102"), "en"), "CP2102");
        assert_eq!(
            port_subtitle(None, None, "zh-CN"),
            rust_i18n::t!("port_row_subtitle_unknown", locale = "zh-CN").to_string()
        );
    }

    #[test]
    fn applying_a_recent_connection_keeps_the_selected_port() {
        let current = ConnectParams {
            port_name: "COM3".to_owned(),
            ..ConnectParams::default()
        };
        let recent = ConnectParams {
            port_name: "COM7".to_owned(),
            baud_rate: 9_600,
            data_bits: 7,
            parity: Parity::Even,
            stop_bits: 2,
            flow_control: janus_core::SerialFlowControl::RtsCts,
        };

        let applied = apply_recent(&current, &recent);

        assert_eq!(applied.port_name, "COM3");
        assert_eq!(applied.baud_rate, 9_600);
        assert_eq!(applied.data_bits, 7);
        assert_eq!(applied.parity, Parity::Even);
        assert_eq!(applied.stop_bits, 2);
        assert_eq!(applied.flow_control, recent.flow_control);
    }
}
