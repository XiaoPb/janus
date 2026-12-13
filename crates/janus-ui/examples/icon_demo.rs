use gpui_kit::assets::Assets;
use gpui_kit::component::{Icon, IconName};
use gpui_kit::*;

struct IconDemo;

impl Render for IconDemo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_4()
            .p_4()
            .bg(rgb(0x1e1e1e))
            .text_color(rgb(0xcccccc))
            .child(
                div()
                    .text_xl()
                    .font_weight(FontWeight::BOLD)
                    .child("Janus UI Icons Demo"),
            )
            // Sidebar icons
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_lg().child("Sidebar Icons:"))
                    .child(icon_row("Network (Connect)", IconName::Network))
                    .child(icon_row("SquareTerminal", IconName::SquareTerminal))
                    .child(icon_row("ChartPie (Plot)", IconName::ChartPie))
                    .child(icon_row("Settings2 (Tools)", IconName::Settings2))
                    .child(icon_row("Settings", IconName::Settings)),
            )
            // Title bar icons
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .mt_4()
                    .child(div().text_lg().child("Title Bar Icons:"))
                    .child(icon_row("Menu", IconName::Menu))
                    .child(icon_row("Search", IconName::Search))
                    .child(icon_row("Globe", IconName::Globe))
                    .child(icon_row("Sun", IconName::Sun))
                    .child(icon_row("ChevronDown", IconName::ChevronDown))
                    .child(icon_row("Minus", IconName::Minus))
                    .child(icon_row("Maximize", IconName::Maximize))
                    .child(icon_row("Minimize", IconName::Minimize))
                    .child(icon_row("CircleX", IconName::CircleX)),
            )
    }
}

fn icon_row(label: &str, icon: IconName) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .hover(|style| style.bg(rgb(0x2d2d2d)))
        .child(
            div()
                .w(px(24.0))
                .h(px(24.0))
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(icon)),
        )
        .child(div().child(label.to_owned()))
}

fn main() {
    gpui_kit::application().with_assets(Assets).run(|cx| {
        gpui_kit::init(cx);
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: point(px(100.0), px(100.0)),
                    size: size(px(400.0), px(600.0)),
                })),
                titlebar: Some(TitlebarOptions {
                    title: Some("Janus UI - Icon Demo".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(|_| IconDemo),
        )
        .detach_and_log_err(cx);
    });
}
