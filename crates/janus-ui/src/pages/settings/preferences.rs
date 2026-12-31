//! Per-category snapshots. Nothing here starts I/O or mutates active sessions.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Section {
    #[default]
    Appearance,
    Language,
    Terminal,
    Connection,
    Plot,
    Storage,
    Mcp,
    Shortcuts,
    About,
}
use crate::{pages::connect::TerminalEncoding, ui::ListDensity};
use Section::*;

// The original picker labelled compact=false "Comfortable".
fn read_density<'de, D: serde::Deserializer<'de>>(de: D) -> Result<ListDensity, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Saved {
        Named(ListDensity),
        Legacy(bool),
    }
    Ok(match <Saved as serde::Deserialize>::deserialize(de)? {
        Saved::Named(value) => value,
        Saved::Legacy(true) => ListDensity::Compact,
        Saved::Legacy(false) => ListDensity::Comfortable,
    })
}
pub const SECTIONS: [Section; 9] = [
    Appearance, Language, Terminal, Connection, Plot, Storage, Mcp, Shortcuts, About,
];
impl Section {
    pub fn label_key(self) -> &'static str {
        match self {
            Appearance => "prefs_appearance",
            Language => "prefs_language_and_time",
            Terminal => "prefs_terminal",
            Connection => "prefs_connection_defaults",
            Plot => "prefs_plot_and_csv",
            Storage => "prefs_data_and_storage",
            Mcp => "prefs_mcp",
            Shortcuts => "prefs_shortcuts",
            About => "prefs_about_and_diagnostics",
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    Default,
    Accent,
    Workspace,
    Mist,
    Jade,
    Lilac,
    Sand,
    Rose,
    Indigo,
    Red,
    Teal,
    Slate,
    Custom,
}

/// "Transport default" preserves the prior native BLE HEX behavior and
/// pre-existing v1 reception preferences on transports that used them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TerminalFormat {
    #[default]
    TransportDefault,
    Text,
    Hex,
}
impl TerminalFormat {
    pub(crate) const ALL: [Self; 3] = [Self::TransportDefault, Self::Text, Self::Hex];

    pub(crate) const fn is_default(&self) -> bool {
        matches!(self, Self::TransportDefault)
    }

    pub(crate) fn select(self, default_hex: bool) -> bool {
        match self {
            Self::TransportDefault => default_hex,
            Self::Text => false,
            Self::Hex => true,
        }
    }
}

fn ignore_legacy_bubbles<'de, D: serde::Deserializer<'de>>(d: D) -> Result<(), D::Error> {
    <serde::de::IgnoredAny as serde::Deserialize>::deserialize(d).map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Values {
    pub theme: usize,
    pub accent: usize,
    // The Windows RGB itself is transient. Keep the manual selection for fallback.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow_windows_accent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_accent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_background: Option<u32>,
    // Older v1 files may contain global MQTT colors. Consume only that retired
    // field, preserving strict validation of every other preference.
    #[serde(
        default,
        rename = "mqtt_bubbles",
        skip_serializing,
        deserialize_with = "ignore_legacy_bubbles"
    )]
    pub(super) legacy_mqtt_bubbles: (),
    #[serde(default = "super::artwork::default_selection")]
    pub artwork: Option<super::artwork::Selection>,
    /// Extra component transparency, relative to the selected material.
    #[serde(default)]
    pub component_transparency: u8,
    // Absent in earlier v1 snapshots and bundled recipes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<Tint>,
    #[serde(alias = "compact", deserialize_with = "read_density")]
    pub density: ListDensity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface_font: Option<String>,
    pub size: u8,
    pub material: usize,
    // Older snapshots stored only a request, not permission for desktop Acrylic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native_acrylic: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub native_transparent: bool,
    #[serde(default = "opaque")]
    pub opacity: u8,
    pub reduce: bool,
    #[serde(default)]
    pub dark_gray: bool,
    pub contrast: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) main_sidebar_expanded: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) device_sidebar_expanded: bool,
    pub english: bool,
    pub utc: bool,
    pub slash: bool,
    pub twelve: bool,
    pub millis: bool,
    pub font: usize,
    pub terminal_size: u8,
    // Historical RX preference was honored outside native BLE.
    pub hex: bool,
    #[serde(default, skip_serializing_if = "TerminalFormat::is_default")]
    pub(crate) receive_format: TerminalFormat,
    #[serde(default, skip_serializing_if = "TerminalFormat::is_default")]
    pub(crate) send_format: TerminalFormat,
    #[serde(default, skip_serializing_if = "default_encoding")]
    pub(crate) terminal_encoding: TerminalEncoding,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) ansi_colors: bool,
    pub ending: usize,
    pub timestamp: bool,
    #[serde(default)]
    pub rx_only: bool,
    pub wrap: bool,
    pub scroll: bool,
    pub baud: u32,
    #[serde(default = "default_bits")]
    pub data_bits: u8,
    // Legacy frame indices 8N1 / 8E1 / 8O1 match None / Even / Odd.
    #[serde(rename = "frame")]
    pub parity: usize,
    #[serde(default)]
    pub stop: usize,
    pub flow: usize,
    pub ble: u16,
    pub tcp: u16,
    pub mqtt: u16,
    #[serde(default = "default_rtt_reconnect_delay_ms")]
    pub(crate) rtt_reconnect_delay_ms: u32,
    pub header: bool,
    pub skip: u32,
    pub stats: bool,
    pub linked: bool,
    pub window: u16,
    pub path: String,
    #[serde(default)]
    pub(crate) app_log_level: crate::runtime_log::Level,
    #[serde(default, skip_serializing_if = "toolbox_order_empty")]
    pub(crate) toolbox_order: [Vec<String>; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) update_channel: Option<super::release_feed::Channel>,
    #[serde(default = "enabled")]
    pub(super) auto_check_updates: bool,
    #[serde(default = "enabled")]
    pub(super) auto_download_updates: bool,
    // None migrates an old non-empty custom route to explicit/manual and
    // otherwise gives new installations automatic direct-first routing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) update_route_auto: Option<bool>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) update_download_route: String,
    pub lines: u32,
    pub mib: u32,
    pub raw: bool,
    pub text: bool,
}
fn enabled() -> bool {
    true
}
fn default_encoding(encoding: &TerminalEncoding) -> bool {
    *encoding == TerminalEncoding::default()
}
fn default_rtt_reconnect_delay_ms() -> u32 {
    1500
}

fn default_bits() -> u8 {
    8
}
fn opaque() -> u8 {
    100
}
fn toolbox_order_empty(groups: &[Vec<String>; 3]) -> bool {
    groups.iter().all(Vec::is_empty)
}

impl Default for Values {
    fn default() -> Self {
        Self {
            theme: 0,
            accent: 0,
            follow_windows_accent: false,
            custom_accent: None,
            custom_background: None,
            legacy_mqtt_bubbles: (),
            artwork: super::artwork::default_selection(),
            component_transparency: 65,
            tint: None,
            density: ListDensity::Standard,
            interface_font: None,
            size: 14,
            material: crate::theme::material::DEFAULT_INDEX,
            native_acrylic: false,
            native_transparent: false,
            opacity: opaque(),
            reduce: false,
            dark_gray: false,
            contrast: false,
            main_sidebar_expanded: false,
            device_sidebar_expanded: false,
            english: false,
            utc: false,
            slash: false,
            twelve: false,
            millis: true,
            font: 0,
            terminal_size: 14,
            hex: false,
            receive_format: TerminalFormat::default(),
            send_format: TerminalFormat::default(),
            terminal_encoding: TerminalEncoding::default(),
            ansi_colors: false,
            ending: 0,
            timestamp: true,
            rx_only: false,
            wrap: true,
            scroll: true,
            baud: 115200,
            data_bits: default_bits(),
            parity: 0,
            stop: 0,
            flow: 0,
            ble: 10,
            tcp: 5,
            mqtt: 60,
            rtt_reconnect_delay_ms: default_rtt_reconnect_delay_ms(),
            header: true,
            skip: 0,
            stats: true,
            linked: true,
            window: 10,
            path: janus_services::SettingsStore::DATA_ALIAS.into(),
            app_log_level: crate::runtime_log::Level::default(),
            toolbox_order: Default::default(),
            update_channel: None,
            auto_check_updates: true,
            auto_download_updates: true,
            update_route_auto: None,
            update_download_route: String::new(),
            lines: 2000,
            mib: 64,
            raw: true,
            text: false,
        }
    }
}
// Persisted v1 preferences use LF / CRLF / None in this order. Append CR
// without reinterpreting existing preferences. The session selector uses
// None / LF / CR / CRLF instead.
pub(super) const TERMINAL_ENDINGS: [usize; 4] = [1, 3, 0, 2];

impl Values {
    pub(super) fn receive_format_choice(&self) -> TerminalFormat {
        if self.receive_format.is_default() && self.hex {
            TerminalFormat::Hex
        } else {
            self.receive_format
        }
    }

    pub(super) fn set_receive_format(&mut self, format: TerminalFormat) {
        self.hex = format == TerminalFormat::Hex;
        self.receive_format = format;
    }

    pub(super) fn displayed_folder(&self) -> String {
        if self.path.trim().is_empty() || self.path == janus_services::SettingsStore::DATA_ALIAS {
            self.storage_root()
                .map(|root| root.to_string_lossy().into_owned())
                .unwrap_or_else(|| self.path.clone())
        } else {
            self.path.clone()
        }
    }

    pub(crate) fn storage_root(&self) -> Option<std::path::PathBuf> {
        crate::pages::resolve_recording_root(&self.path, std::env::home_dir())
    }

    pub(crate) fn session_ending(&self) -> usize {
        TERMINAL_ENDINGS.get(self.ending).copied().unwrap_or(1)
    }
    pub(super) fn stop_options(&self) -> &'static [&'static str] {
        if self.data_bits == 5 {
            &["1", "2", "1.5"]
        } else {
            &["1", "2"]
        }
    }
    pub(super) fn set_data_bits(&mut self, bits: u8) {
        self.data_bits = bits;
        if self.stop >= self.stop_options().len() {
            self.stop = 0;
        }
    }
    fn copy_section(&mut self, other: &Self, section: Section) {
        macro_rules! copy {($($f:ident),+) => {{$(self.$f=other.$f.clone();)+}}}
        match section {
            Appearance => copy!(
                theme,
                accent,
                follow_windows_accent,
                custom_accent,
                custom_background,
                artwork,
                component_transparency,
                tint,
                density,
                interface_font,
                size,
                material,
                native_acrylic,
                native_transparent,
                opacity,
                reduce,
                dark_gray,
                contrast,
                main_sidebar_expanded,
                device_sidebar_expanded
            ),
            Language => copy!(english, utc, slash, twelve, millis),
            Terminal => copy!(
                font,
                terminal_size,
                hex,
                receive_format,
                send_format,
                terminal_encoding,
                ansi_colors,
                ending,
                timestamp,
                rx_only,
                wrap,
                scroll
            ),
            Connection => copy!(
                baud,
                data_bits,
                parity,
                stop,
                flow,
                ble,
                tcp,
                mqtt,
                rtt_reconnect_delay_ms
            ),
            Plot => copy!(header, skip, stats, linked, window),
            Storage => copy!(path, lines, mib, raw, text, app_log_level),
            _ => {}
        }
    }
    pub fn validate(&self, s: Section) -> Result<(), &'static str> {
        match s {
            Appearance
                if !(10..=24).contains(&self.size)
                    || self.interface_font.as_deref().is_some_and(|s| {
                        s.trim().is_empty() || s.chars().any(char::is_control)
                    })
                    || self.theme >= 3
                    || self.material >= crate::theme::material::PICKER.len()
                    || self.opacity > 100
                    || self.component_transparency > 100
                    || self.artwork.as_ref().is_some_and(|a| {
                        !(5..=100).contains(&a.opacity)
                            || !(4..=48).contains(&a.blur)
                            || a.rim > 100
                            || a.mix > 100
                    })
                    || [self.custom_accent, self.custom_background]
                        .into_iter()
                        .flatten()
                        .any(|v| v > 0xffffff)
                    || self.accent >= super::visual::COLORS.len() =>
            {
                Err("请检查主题、材质与字号（10–24 px）。")
            }
            Terminal
                if !(10..=24).contains(&self.terminal_size)
                    || self.font >= 3
                    || self.ending >= TERMINAL_ENDINGS.len() =>
            {
                Err("请检查终端字号、字体与行尾。")
            }
            Connection
                if self.baud == 0
                    || !(5..=8).contains(&self.data_bits)
                    || self.parity >= 3
                    || self.stop >= self.stop_options().len()
                    || self.flow >= 3
                    || self.ble == 0
                    || self.tcp == 0
                    || self.mqtt == 0
                    || self.rtt_reconnect_delay_ms > 60000 =>
            {
                Err("连接参数无效，请检查速率与超时。")
            }
            Plot if self.window == 0 => Err("实时窗口必须大于 0 秒。"),
            Storage if !valid_directory(&self.path) => {
                Err("目录无效：使用 Documents 下的相对目录或绝对路径，不含 .. 和保留字符。")
            }
            Storage if !self.raw && !self.text => Err("至少预选一种记录格式。"),
            Storage if self.lines == 0 || self.mib == 0 => Err("显示行数和分段大小必须为正。"),
            Mcp | Shortcuts | About => Err("只读分类。"),
            _ => Ok(()),
        }
    }
    #[cfg(test)]
    pub fn example(&self) -> String {
        let date = if self.slash {
            "2026/12/13"
        } else {
            "2026-12-13"
        };
        let time = match (self.utc, self.twelve) {
            (true, true) => "01:25:18 PM",
            (true, false) => "13:25:18",
            (false, true) => "09:25:18 PM",
            (false, false) => "21:25:18",
        };
        let (base, ampm) = time.split_at(8);
        format!(
            "{date} {base}{}{ampm} {}",
            if self.millis { ".427" } else { "" },
            if self.utc { "UTC" } else { "UTC+8" }
        )
    }
}
fn valid_directory(path: &str) -> bool {
    if crate::pages::resolve_recording_root(path, std::env::home_dir()).is_none() {
        return false;
    }
    if path.trim().is_empty() || path == janus_services::SettingsStore::DATA_ALIAS {
        return true;
    }
    let path = path.replace('\\', "/");
    if cfg!(not(windows)) && path.starts_with('/') {
        return !path.chars().any(char::is_control);
    }
    let bytes = path.as_bytes();
    let tail = if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1..3] == *b":/" {
        if bytes.len() == 3 {
            return true;
        }
        &path[3..]
    } else if let Some(local) = path.strip_prefix("Documents/") {
        local
    } else {
        return false;
    };
    !tail.is_empty()
        && tail.split('/').all(|s| {
            let name = s.split('.').next().unwrap_or("").to_ascii_uppercase();
            !s.is_empty()
                && !s.ends_with(['.', ' '])
                && !s.chars().any(|c| c.is_control() || ":*?\"<>|".contains(c))
                && !matches!(name.as_str(), "CON" | "NUL" | "AUX" | "PRN")
                && !((name.starts_with("COM") || name.starts_with("LPT"))
                    && name.len() == 4
                    && matches!(name.as_bytes()[3], b'1'..=b'9'))
        })
}
pub trait SettingsApi {
    fn commit(&mut self, category: Section, snapshot: &Values) -> Result<(), &'static str>;
}
pub struct MemoryOnly;
impl SettingsApi for MemoryOnly {
    fn commit(&mut self, category: Section, snapshot: &Values) -> Result<(), &'static str> {
        snapshot.validate(category)
    }
}
#[derive(Clone, Copy)]
pub enum Feedback {
    Message(&'static str),
    SaveFailed(&'static str),
}
#[derive(Default)]
pub struct Drafts {
    pub section: Section,
    pub applied: Values,
    pub draft: Values,
    pub note: Option<Feedback>,
}
impl Drafts {
    pub fn dirty(&self, s: Section) -> bool {
        let mut next = self.applied.clone();
        next.copy_section(&self.draft, s);
        next != self.applied
    }
    pub fn reset(&mut self) {
        self.draft.copy_section(&Values::default(), self.section);
        self.note = None;
    }
    pub fn discard(&mut self) {
        self.draft.copy_section(&self.applied, self.section);
        self.note = None;
    }
    pub fn apply(&mut self, api: &mut impl SettingsApi) -> Result<(), &'static str> {
        let s = self.section;
        if !self.dirty(s) {
            return Err("本页没有更改。");
        }
        let mut next = self.applied.clone();
        next.copy_section(&self.draft, s);
        next.validate(s)?;
        api.commit(s, &next)?;
        self.applied = next;
        Ok(())
    }
}
pub fn diagnostic(version: &str, platform: &str, mock: bool) -> String {
    format!(
        "Janus {version} · {platform} · {}",
        if mock { "Mock" } else { "Hardware" }
    )
}
/// UI-only boundary: never infer success from a copy request.
#[cfg(test)]
pub fn copy_result(summary: &str, write: impl FnOnce(&str) -> Result<(), ()>) -> &'static str {
    match write(summary) {
        Ok(()) => "已复制诊断摘要。",
        Err(()) => "未复制：剪贴板不可用，摘要仍可查看或重试。",
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retired_mqtt_bubble_colors_are_read_only_and_do_not_reset_preferences() {
        let expected = Values {
            custom_accent: Some(0x123456),
            size: 17,
            mqtt: 8883,
            ..Values::default()
        };
        let mut old = serde_json::to_value(&expected).unwrap();
        old["mqtt_bubbles"] = serde_json::json!({
            "light_rx": 0x0099cc, "light_tx": 0x99cc00,
            "dark_rx": 0x9900cc, "dark_tx": 0xcc9900
        });
        let restored: Values = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(restored, expected);
        let saved = serde_json::to_value(&restored).unwrap();
        assert!(saved.get("mqtt_bubbles").is_none());
        assert_eq!(serde_json::from_value::<Values>(saved).unwrap(), expected);
        old["unexpected_field"] = serde_json::json!(true);
        assert!(serde_json::from_value::<Values>(old).is_err());
    }

    #[test]
    fn interface_font_is_optional_and_independent() {
        let mut p = Drafts {
            section: Appearance,
            ..Default::default()
        };
        let old = serde_json::to_string(&p.applied).unwrap();
        assert!(!old.contains("interface_font"));
        assert_eq!(
            serde_json::from_str::<Values>(&old).unwrap().interface_font,
            None
        );
        p.draft.interface_font = Some("Example".into());
        p.draft.font = 1;
        p.apply(&mut MemoryOnly).unwrap();
        let restored: Values =
            serde_json::from_str(&serde_json::to_string(&p.applied).unwrap()).unwrap();
        assert_eq!(restored.interface_font.as_deref(), Some("Example"));
        assert_eq!(restored.font, 0);
        p.draft.interface_font = None;
        p.discard();
        assert_eq!(p.draft.interface_font, restored.interface_font);
    }
    #[test]
    fn font_extremes_apply_and_discard_independently() {
        for (ui, terminal) in [(10, 24), (24, 10)] {
            let mut p = Drafts {
                section: Appearance,
                ..Default::default()
            };
            p.draft.size = ui;
            p.draft.terminal_size = terminal;
            p.apply(&mut MemoryOnly).unwrap();
            assert_eq!((p.applied.size, p.applied.terminal_size), (ui, 14));
            assert_eq!(p.draft.terminal_size, terminal);
            p.draft.size = 14;
            p.section = Terminal;
            p.apply(&mut MemoryOnly).unwrap();
            assert_eq!(p.draft.size, 14);
            p.draft.terminal_size = 14;
            p.section = Appearance;
            p.discard();
            assert_eq!((p.draft.size, p.draft.terminal_size), (ui, 14));
            p.section = Terminal;
            p.discard();
            assert_eq!((p.draft.size, p.draft.terminal_size), (ui, terminal));
        }
    }
    #[test]
    fn font_drafts_only_apply_in_their_own_section_and_roundtrip() {
        let mut p = Drafts {
            section: Terminal,
            ..Default::default()
        };
        p.draft.size = 20;
        p.draft.font = 1;
        p.draft.terminal_size = 24;
        assert_eq!((p.applied.font, p.applied.terminal_size), (0, 14));
        p.apply(&mut MemoryOnly).unwrap();
        assert_eq!(
            (p.applied.size, p.applied.font, p.applied.terminal_size),
            (14, 1, 24)
        );
        p.section = Appearance;
        p.apply(&mut MemoryOnly).unwrap();
        let saved: Values =
            serde_json::from_slice(&serde_json::to_vec(&p.applied).unwrap()).unwrap();
        assert_eq!((saved.size, saved.font, saved.terminal_size), (20, 1, 24));
    }
    #[test]
    fn terminal_scope_is_backward_compatible_and_isolated() {
        let mut old = serde_json::to_value(Values::default()).unwrap();
        old.as_object_mut().unwrap().remove("rx_only");
        let mut values: Values = serde_json::from_value(old).unwrap();
        assert!(!values.rx_only);
        let mut draft = values.clone();
        draft.rx_only = true;
        values.copy_section(&draft, Connection);
        assert!(!values.rx_only);
        values.copy_section(&draft, Terminal);
        assert!(values.rx_only);
        assert_eq!(
            values,
            serde_json::from_str(&serde_json::to_string(&values).unwrap()).unwrap()
        );
    }
    #[test]
    fn terminal_cr_is_opt_in_and_preserves_legacy_session_endings() {
        let mut p = Drafts {
            section: Terminal,
            ..Default::default()
        };
        for (stored, session) in [(0, 1), (1, 3), (2, 0), (3, 2)] {
            p.draft.ending = stored;
            assert_eq!(p.draft.session_ending(), session);
            assert!(p.draft.validate(Terminal).is_ok());
        }
        assert_eq!(p.applied.session_ending(), 1);
        p.apply(&mut MemoryOnly).unwrap();
        assert_eq!(p.applied.session_ending(), 2);
        p.draft.ending = 4;
        assert!(p.apply(&mut MemoryOnly).is_err());
        assert_eq!(p.applied.session_ending(), 2);
        p.discard();
        assert_eq!(p.draft.ending, 3);
    }
    #[test]
    fn clock_preview_matches_mock_offset_without_localized_suffixes() {
        let mut v = Values {
            slash: false,
            utc: false,
            twelve: true,
            millis: true,
            ..Default::default()
        };
        assert_eq!(v.example(), "2026-12-13 09:25:18.427 PM UTC+8");
        v.utc = true;
        v.slash = true;
        v.twelve = false;
        v.millis = false;
        assert_eq!(v.example(), "2026/12/13 13:25:18 UTC");
    }

    #[test]
    fn serial_defaults_migrate_and_validate_frame_combinations() {
        for parity in 0..3 {
            let mut legacy = serde_json::to_value(Values::default()).unwrap();
            let obj = legacy.as_object_mut().unwrap();
            obj.remove("data_bits");
            obj.remove("stop");
            legacy["frame"] = parity.into();
            let v: Values = serde_json::from_value(legacy).unwrap();
            assert_eq!((v.data_bits, v.parity, v.stop), (8, parity, 0));
            assert!(v.validate(Connection).is_ok());
        }
        let mut p = Drafts {
            section: Connection,
            ..Default::default()
        };
        p.draft.set_data_bits(5);
        p.draft.stop = 2;
        p.draft.parity = 1;
        p.apply(&mut MemoryOnly).unwrap();
        assert_eq!(
            p.applied,
            serde_json::from_value::<Values>(serde_json::to_value(&p.applied).unwrap()).unwrap()
        );
        p.draft.set_data_bits(7);
        assert_eq!(p.draft.stop, 0);
        p.draft.stop = 2;
        assert!(p.apply(&mut MemoryOnly).is_err());
        p.discard();
        assert_eq!((p.draft.data_bits, p.draft.parity, p.draft.stop), (5, 1, 2));
        p.reset();
        assert_eq!((p.draft.data_bits, p.draft.parity, p.draft.stop), (8, 0, 0));
        for bits in [4, 9] {
            p.draft.data_bits = bits;
            assert!(p.apply(&mut MemoryOnly).is_err());
        }
    }
    #[test]
    fn settings_draft_isolation() {
        let mut p = Drafts::default();
        let v = &p.applied;
        assert_eq!(
            (v.baud, v.parity, v.flow, v.ble, v.tcp, v.mqtt),
            (115200, 0, 0, 10, 5, 60)
        );
        assert_eq!(
            (v.header, v.skip, v.stats, v.linked, v.window),
            (true, 0, true, true, 10)
        );
        let path = if cfg!(windows) {
            "D:/logs"
        } else {
            "/tmp/logs"
        };
        p.draft.size = 20;
        p.draft.path = path.into();
        p.apply(&mut MemoryOnly).unwrap();
        assert_eq!(p.applied.path, janus_services::SettingsStore::DATA_ALIAS);
        p.reset();
        assert_eq!(p.draft.size, 14);
        assert_eq!(p.applied.size, 20);
        p.discard();
        assert_eq!(p.draft.size, 20);
        assert_eq!(p.draft.path, path);
        p.section = Storage;
        let active = p.applied.clone();
        p.apply(&mut MemoryOnly).unwrap();
        assert_eq!(active.path, janus_services::SettingsStore::DATA_ALIAS);
        assert_eq!(p.applied.path, path);
        assert!(!p.dirty(Storage));
    }
    #[test]
    fn platform_default_and_explicit_folders_survive_reload() {
        let mut p = Drafts {
            section: Storage,
            ..Default::default()
        };
        let expected = crate::platform_paths::default_recording_root().unwrap();
        assert_eq!(
            std::path::Path::new(&p.draft.displayed_folder()),
            expected.as_path()
        );
        for path in [
            "Documents/Janus",
            if cfg!(windows) {
                "D:/logs"
            } else {
                "/tmp/logs"
            },
        ] {
            p.draft.path = path.into();
            p.apply(&mut MemoryOnly).unwrap();
            let saved = serde_json::to_vec(&p.applied).unwrap();
            let restored: Values = serde_json::from_slice(&saved).unwrap();
            assert_eq!(restored.displayed_folder(), path);
        }
        p.reset();
        p.apply(&mut MemoryOnly).unwrap();
        assert_eq!(p.applied.path, "data");
        assert_eq!(
            std::path::Path::new(&p.applied.displayed_folder()),
            expected.as_path()
        );
        assert!(!valid_directory("data/private"));
    }

    #[test]
    fn legacy_rtt_delay_defaults_and_custom_delay_validates() {
        let mut legacy = serde_json::to_value(Values::default()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("rtt_reconnect_delay_ms");
        let mut value: Values = serde_json::from_value(legacy).unwrap();
        assert_eq!(value.rtt_reconnect_delay_ms, 1500);
        for delay in [0, 500, 1500, 60000] {
            value.rtt_reconnect_delay_ms = delay;
            assert!(value.validate(Connection).is_ok());
            let roundtrip: Values =
                serde_json::from_value(serde_json::to_value(&value).unwrap()).unwrap();
            assert_eq!(roundtrip.rtt_reconnect_delay_ms, delay);
        }
        value.rtt_reconnect_delay_ms = 60001;
        assert!(value.validate(Connection).is_err());
    }

    #[test]
    fn legacy_storage_preferences_default_to_info_and_persist_log_level() {
        use crate::runtime_log::Level;
        let mut legacy = serde_json::to_value(Values::default()).unwrap();
        legacy.as_object_mut().unwrap().remove("app_log_level");
        let mut stored: Values = serde_json::from_value(legacy).unwrap();
        assert_eq!(stored.app_log_level, Level::Info);
        stored.app_log_level = Level::Trace;
        let saved = serde_json::to_value(&stored).unwrap();
        assert_eq!(saved["app_log_level"], "trace");
        assert_eq!(serde_json::from_value::<Values>(saved).unwrap(), stored);
    }

    #[test]
    fn rejects_invalid_input_and_failed_save() {
        struct Fail(&'static str);
        impl SettingsApi for Fail {
            fn commit(&mut self, _: Section, _: &Values) -> Result<(), &'static str> {
                Err(self.0)
            }
        }
        let mut p = Drafts {
            section: Storage,
            ..Default::default()
        };
        assert!(valid_directory(""));
        for bad in [
            "D:/../file",
            "C:foo",
            "D:/COM9.txt",
            "Documents/err?",
            "D:/a//b",
            "D:/foo.",
        ] {
            p.draft.path = bad.into();
            assert!(p.apply(&mut MemoryOnly).is_err());
        }
        p.draft.path = if cfg!(windows) {
            r"D:\data"
        } else {
            "/tmp/janus-storage"
        }
        .into();
        for error in ["denied", "disk full"] {
            assert_eq!(p.apply(&mut Fail(error)), Err(error));
            assert_eq!(p.applied.path, janus_services::SettingsStore::DATA_ALIAS);
            assert!(p.dirty(Storage));
        }
        p.section = Appearance;
        p.draft.size = 25;
        assert!(p.apply(&mut MemoryOnly).is_err());
    }
    #[test]
    fn diagnostics_are_allowlisted() {
        let s = diagnostic("1", "windows", true);
        assert!(copy_result(&s, |_| Err(())).starts_with("未复制"));
        let mut sink = String::new();
        assert!(
            copy_result(&s, |v| {
                sink.push_str(v);
                Ok(())
            })
            .starts_with("已复制")
        );
        assert_eq!(sink, s);
        assert_eq!(diagnostic("1", "windows", true), "Janus 1 · windows · Mock");
        assert_eq!(
            diagnostic("1", "windows", false),
            "Janus 1 · windows · Hardware"
        );
    }
}
