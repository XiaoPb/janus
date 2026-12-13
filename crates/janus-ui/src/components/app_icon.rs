//! Janus functional glyphs. The parent button owns the accessible label,
//! tooltip, focus ring, disabled semantics and hit area; glyph size is independent.
//! Use the theme's foreground token via Styled::text_color, not a hardcoded fill.

use gpui_kit::{App, Hsla, IntoElement, RenderOnce, StyleRefinement, Styled, Svg, Window, px, svg};

/// Display these notices together when packaging Janus or building its About view.
pub const REMIX_NOTICE: &str = include_str!("../../../../assets/icons/remix/NOTICE.md");
pub const REMIX_LICENSE: &str = include_str!("../../../../assets/icons/remix/License");

macro_rules! icon_map {
    ($($key:ident => $file:literal,)+) => {
        #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
        pub enum IconId { $($key,)+ }

        impl IconId {
            pub const ALL: &'static [Self] = &[$(Self::$key,)+];

            pub const fn key(self) -> &'static str {
                match self { $(Self::$key => stringify!($key),)+ }
            }

            fn bytes(self) -> &'static [u8] {
                match self {
                    $(Self::$key => include_bytes!(concat!("../../../../assets/icons/remix/", $file)),)+
                }
            }
        }

        impl std::str::FromStr for IconId {
            type Err = &'static str;
            fn from_str(key: &str) -> Result<Self, Self::Err> {
                match key {
                    $(stringify!($key) => Ok(Self::$key),)+
                    _ => Err("unknown Janus icon ID"),
                }
            }
        }
    }
}

icon_map! {
    Home => "Buildings/home-5-line.svg",
    Uart => "Device/usb-line.svg",
    Ble => "Device/bluetooth-line.svg",
    Tcp => "Business/global-line.svg",
    Mqtt => "Finance/exchange-line.svg",
    Protocols => "Development/code-box-line.svg",
    Plot => "Business/line-chart-line.svg",
    Tools => "Design/tools-line.svg",
    Settings => "System/settings-3-line.svg",
    Search => "System/search-2-line.svg",
    ToggleSidebar => "System/side-bar-line.svg",
    Add => "System/add-line.svg",
    Close => "System/close-line.svg",
    Expand => "Arrows/arrow-down-s-line.svg",
    Pause => "Media/pause-line.svg",
    Resume => "Media/play-line.svg",
    Send => "Business/send-plane-2-line.svg",
    Save => "Device/save-3-line.svg",
    Record => "Media/record-circle-line.svg",
    Export => "System/download-2-line.svg",
    OpenFolder => "Document/folder-open-line.svg",
    Clear => "System/delete-bin-6-line.svg",
    Warning => "System/error-warning-line.svg",
    Info => "System/information-line.svg",
    Retry => "System/refresh-line.svg",
    Time => "System/time-line.svg",
    Terminal => "Development/terminal-box-line.svg",
    History => "System/history-line.svg",
    Copy => "Document/file-copy-line.svg",
    Success => "System/checkbox-circle-line.svg",
    More => "System/more-2-fill.svg",
    WindowMinimize => "System/subtract-line.svg",
    WindowMaximize => "Design/square-line.svg",
    WindowRestore => "Document/file-copy-line.svg",
    Theme => "Design/contrast-2-line.svg",
    Keyboard => "Device/keyboard-line.svg",
    Code => "Development/code-s-slash-line.svg",
    Hash => "Editor/hashtag.svg",
    Pulse => "Health & Medical/pulse-line.svg",
    Barcode => "Device/barcode-line.svg",
    Right => "Arrows/arrow-right-s-line.svg",
    Language => "Editor/translate-2.svg",

}

/// Inline GPUI SVG: no filesystem, default icon pack or application asset-source setup.
#[derive(IntoElement)]
pub struct Icon(Svg);

impl Icon {
    pub fn new(id: IconId) -> Self {
        Self(svg().data(id.bytes()).size(px(18.)).flex_none())
    }

    // gpui-pre's inline Svg::paint skips the draw entirely when its *own*
    // text.color is absent. Resolve currentColor after the parent is styled,
    // preserving explicit glyph colors and other caller-specified styles.
    fn into_svg(mut self, inherited: Hsla) -> Svg {
        self.0.text_style().color.get_or_insert(inherited);
        self.0
    }
}

impl Styled for Icon {
    fn style(&mut self) -> &mut StyleRefinement {
        self.0.style()
    }
}

impl RenderOnce for Icon {
    fn render(self, window: &mut Window, _: &mut App) -> impl IntoElement {
        self.into_svg(window.text_style().color)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::rgb;

    #[test]
    fn every_semantic_key_resolves_to_the_exact_offline_file() {
        let manifest: serde_json::Value =
            serde_json::from_str(include_str!("../../../../assets/icons/remix/manifest.json"))
                .unwrap();
        let icons = manifest["icons"].as_array().unwrap();
        assert_eq!(icons.len(), IconId::ALL.len());
        for (row, &id) in icons.iter().zip(IconId::ALL) {
            assert_eq!(row["key"], id.key());
            assert_eq!(id.key().parse::<IconId>(), Ok(id));
            let path = row["upstreamPath"]
                .as_str()
                .unwrap()
                .strip_prefix("icons/")
                .unwrap();
            let root =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons/remix");
            assert_eq!(id.bytes(), std::fs::read(root.join(path)).unwrap());
        }
        assert!("home-5-line".parse::<IconId>().is_err());
        assert!(REMIX_LICENSE.starts_with("Remix Icon License v1.0"));
        assert!(REMIX_NOTICE.contains("Remix Design"));
    }

    #[test]
    fn construct_controls_at_supported_sizes_and_contrasts() {
        for id in [IconId::Home, IconId::Close, IconId::Search] {
            for size in [16., 18., 20.] {
                for ink in [0x18222b, 0xf4f7ff, 0x798392] {
                    let mut glyph = Icon::new(id)
                        .size(px(size))
                        .text_color(rgb(ink))
                        .into_svg(rgb(0x010203).into());
                    assert_eq!(glyph.text_style().color, Some(rgb(ink).into()));
                }
            }
        }
    }

    #[test]
    fn uncolored_shell_glyphs_bind_the_visible_parent_ink() {
        for &id in IconId::ALL {
            for ink in [0x18222b, 0xf4f7ff, 0x0067bf, 0xffffff] {
                let inherited = Hsla::from(rgb(ink));
                let mut glyph = Icon::new(id).into_svg(inherited);
                assert_eq!(glyph.text_style().color, Some(inherited), "{id:?}");
            }
        }
    }

    #[test]
    fn gpui_masks_have_ink_and_negative_space_at_shell_sizes() {
        use gpui_kit::{DevicePixels, SvgRenderer, SvgSize, size};
        use std::sync::Arc;
        let renderer = SvgRenderer::new(Arc::new(()));
        for &id in IconId::ALL {
            let tree = renderer.parse_svg(id.bytes()).unwrap();
            for logical in [16_f32, 17., 18., 20.] {
                for scale in [1., 1.25, 1.5, 2.] {
                    let side = DevicePixels((logical * scale).round() as i32);
                    let frame = renderer
                        .render_parsed(&tree, SvgSize::ExactSize(size(side, side)))
                        .unwrap();
                    assert_eq!(frame.size(0), size(side, side));
                    let rgba = frame.as_bytes(0).unwrap();
                    let ink: usize = rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|p| usize::from(p[3]))
                        .sum();
                    let coverage = ink as f32 / (255. * (side.0 * side.0) as f32);
                    assert!(
                        (0.01..0.92).contains(&coverage),
                        "{id:?} at {side:?}: {coverage}"
                    );
                }
            }
        }
    }
}
