use crate::{JanusApp, Route, components::app_icon::Icon, ui::Tokens};
use gpui_kit::*;
use janus_services::Language;

pub fn render(app: &JanusApp, cx: &mut Context<JanusApp>) -> AnyElement {
    let en = app.language == Language::English;
    let t = Tokens::for_theme(app.theme);
    let word = |zh: &'static str, eg: &'static str| if en { eg } else { zh };
    let heading = if app.record_picker {
        word("选择记录会话", "Choose a recording session")
    } else {
        word("欢迎使用 Janus", "Welcome to Janus")
    };
    let mut pane = div()
        .id("welcome")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .p_6()
        .gap_4()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(heading),
        )
        .child(
            div()
                .text_color(rgb(t.ink_muted))
                .text_sm()
                .child(if app.record_picker {
                    word(
                        "只打开记录面板，不会自动开始保存。",
                        "Opens recording controls without starting capture.",
                    )
                } else {
                    word(
                        "选择连接方式，或直接打开 CSV 分析数据。",
                        "Choose a connection or open a CSV without a device.",
                    )
                }),
        );
    let mut shortcuts = div().flex().flex_wrap().gap_2();
    for route in [
        Route::Uart,
        Route::Ble,
        Route::Tcp,
        Route::Mqtt,
        Route::Plot,
    ] {
        if app.record_picker && route == Route::Plot {
            continue;
        }
        let label = route.pinned(app.language);
        let open = move |this: &mut JanusApp, cx: &mut Context<JanusApp>| {
            this.goto(route);
            this.select_tab(None);
            cx.notify();
        };
        shortcuts = shortcuts.child(
            div()
                .id(("welcome", route as usize))
                .w(px(171.))
                .h(px(86.))
                .rounded_lg()
                .border_1()
                .border_color(rgb(t.line))
                .bg(rgb(t.surface))
                .p_3()
                .flex()
                .flex_col()
                .justify_between()
                .cursor_pointer()
                .aria_label(label.clone())
                .tab_index(0)
                .hover(move |s| s.bg(rgb(t.surface_hover)))
                .focus(move |s| s.border_color(rgb(t.accent)))
                .on_click(cx.listener(move |this, _, _, cx| open(this, cx)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                    if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                        open(this, cx);
                        cx.stop_propagation()
                    }
                }))
                .child(
                    Icon::new(route.icon())
                        .size(px(21.))
                        .text_color(rgb(t.accent)),
                )
                .child(label),
        );
    }
    pane = pane.child(shortcuts).child(
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .child(word("当前会话", "Open sessions")),
    );
    let mut count = 0;
    for route in Route::ALL.into_iter().filter(|r| r.is_device()) {
        for (id, label) in app.devices_ui.tabs(route.key()) {
            let record = app.record_picker;
            pane = pane.child(crate::components::title_bar::action(
                format!("resume-{id}"),
                format!("{}   /   {label}", route.title(app.language)),
                route.icon(),
                true,
                false,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.goto(route);
                    this.select_tab(Some(id));
                    if record {
                        this.devices_ui.open_record_panel(route.key())
                    }
                    cx.notify();
                }),
            ));
            count += 1;
        }
    }
    if count == 0 {
        pane = pane.child(div().text_sm().text_color(rgb(t.ink_muted)).child(word(
            "暂无会话，请先选择连接方式。",
            "No sessions yet. Choose a connection above.",
        )));
    }
    pane.into_any_element()
}
