//! Janus functional glyphs. The parent button owns the accessible label,
//! tooltip, focus ring, disabled semantics and hit area; glyph size is independent.
//! Use the theme's foreground token via Styled::text_color, not a hardcoded fill.

use gpui_kit::{App, Hsla, IntoElement, RenderOnce, StyleRefinement, Styled, Svg, Window, px, svg};

/// Display these notices together when packaging Janus or building its About view.
#[cfg(test)]
const TABLER_NOTICE: &str = include_str!("../../../../assets/icons/tabler/NOTICE.md");
#[cfg(test)]
const TABLER_LICENSE: &str = include_str!("../../../../assets/icons/tabler/LICENSE");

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
                    $(Self::$key => include_bytes!(concat!("../../../../assets/icons/tabler/", $file)),)+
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
    Home => "outline/home.svg",
    Uart => "outline/usb.svg",
    Ble => "outline/bluetooth.svg",
    Tcp => "outline/plug-connected.svg",
    Mqtt => "outline/broadcast.svg",
    Protocols => "outline/schema.svg",
    Dashboard => "outline/layout-dashboard.svg",
    Plot => "outline/chart-line.svg",
    Tools => "outline/tools.svg",
    Settings => "outline/settings.svg",
    Search => "outline/search.svg",
    ToggleSidebar => "outline/layout-sidebar-left-collapse.svg",
    Add => "outline/plus.svg",
    Close => "outline/x.svg",
    Expand => "outline/chevron-down.svg",
    Pause => "outline/player-pause.svg",
    Resume => "outline/player-play.svg",
    Send => "outline/send.svg",
    Save => "outline/device-floppy.svg",
    Record => "filled/player-record.svg",
    Export => "outline/download.svg",
    OpenFolder => "outline/folder-open.svg",
    Clear => "outline/trash.svg",
    Warning => "outline/alert-triangle.svg",
    Info => "outline/info-circle.svg",
    Retry => "outline/refresh.svg",
    Time => "outline/clock.svg",
    Terminal => "outline/terminal-2.svg",
    History => "outline/history.svg",
    Copy => "outline/clipboard.svg",
    Success => "outline/circle-check.svg",
    More => "outline/dots-vertical.svg",
    WindowMinimize => "outline/minus.svg",
    WindowMaximize => "outline/square.svg",
    WindowRestore => "outline/squares.svg",
    WidgetExpand => "outline/arrows-maximize.svg",
    WidgetCollapse => "outline/arrows-minimize.svg",
    Sun => "outline/sun.svg",
    Moon => "outline/moon.svg",
    Theme => "outline/sun-moon.svg",
    Keyboard => "outline/keyboard.svg",
    Code => "outline/code.svg",
    Hash => "outline/hash.svg",
    Pulse => "outline/activity.svg",
    Barcode => "outline/barcode.svg",
    Right => "outline/chevron-right.svg",
    Language => "outline/language.svg",
    ExpandSidebar => "outline/layout-sidebar-left-expand.svg",
    Density => "outline/layout-rows.svg",
    Queue => "outline/list-numbers.svg",
    Ota => "outline/upload.svg",
    Factory => "outline/building-factory.svg",
    Loopback => "outline/repeat.svg",
    Contrast => "outline/contrast.svg",
    Channels => "outline/adjustments-horizontal.svg",
    Palette => "outline/palette.svg",
    Csv => "outline/file-spreadsheet.svg",
    World => "outline/world.svg",
    Zoom => "outline/zoom-in.svg",
    Connection => "outline/plug.svg",
    // Lucide bot 0.468.0; the license ships with the application.
    Robot => "../lucide/bot.svg",
    Latest => "outline/arrow-bar-to-down.svg",
    Receive => "outline/arrow-down-right.svg",
    WrapText => "outline/text-wrap.svg",
    FollowTail => "outline/arrow-down.svg",
    Disconnect => "outline/plug-off.svg",
    TimeOff => "outline/clock-off.svg",
    WrapOff => "outline/text-wrap-disabled.svg",
    OptionsUp => "outline/chevron-up.svg",
    SearchOff => "outline/search-off.svg",
    BothDirections => "outline/arrows-exchange.svg",
    FollowOff => "outline/arrow-down-dashed.svg",
    TextMode => "outline/letter-case.svg",
    ClearScreen => "outline/eraser.svg",
    RecordStop => "filled/player-stop.svg",
}

/// Inline GPUI SVG: no filesystem, default icon pack or application asset-source setup.
#[derive(IntoElement)]
pub struct Icon(Svg);

impl Icon {
    pub fn new(id: IconId) -> Self {
        Self(
            svg()
                .data(id.bytes())
                .size(px(crate::ui::design::control::NAV_ICON))
                .flex_none(),
        )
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
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../assets/icons/tabler/manifest.json"
        ))
        .unwrap();
        let icons = manifest["icons"].as_array().unwrap();
        let tabler_ids = IconId::ALL
            .iter()
            .copied()
            .filter(|id| *id != IconId::Robot);
        assert_eq!(icons.len(), tabler_ids.clone().count());
        for (row, id) in icons.iter().zip(tabler_ids) {
            assert_eq!(row["key"], id.key());
            assert_eq!(id.key().parse::<IconId>(), Ok(id));
            let path = row["upstreamPath"]
                .as_str()
                .unwrap()
                .strip_prefix("icons/")
                .unwrap();
            let root =
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons/tabler");
            assert_eq!(id.bytes(), std::fs::read(root.join(path)).unwrap());
        }
        let lucide_root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/icons/lucide");
        assert_eq!(
            IconId::Robot.bytes(),
            std::fs::read(lucide_root.join("bot.svg")).unwrap()
        );
        assert_eq!("Robot".parse::<IconId>(), Ok(IconId::Robot));
        assert!(
            std::fs::read_to_string(lucide_root.join("LICENSE"))
                .unwrap()
                .starts_with("ISC License")
        );
        assert!("home".parse::<IconId>().is_err());
        assert!(TABLER_LICENSE.starts_with("MIT License"));
        assert!(TABLER_NOTICE.contains("Paweł Kuna"));
    }

    #[test]
    fn construct_controls_at_supported_sizes_and_contrasts() {
        const TEST_ICON_COLOR: u32 = 0x010203;
        for id in [IconId::Home, IconId::Close, IconId::Search] {
            for size in [14., 16., 18., 20.] {
                for ink in [0x18222b, 0xf4f7ff, 0x798392] {
                    let mut glyph = Icon::new(id)
                        .size(px(size))
                        .text_color(rgb(ink))
                        .into_svg(rgb(TEST_ICON_COLOR).into());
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
            for logical in [14_f32, 15., 16., 17., 18., 19., 20.] {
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
