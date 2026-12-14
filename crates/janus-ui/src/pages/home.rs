use crate::{
    JanusApp, Route,
    components::app_icon::{Icon, IconId},
};
use gpui_kit::{prelude::FluentBuilder, *};
use janus_services::Language;

fn shortcut_columns(inner: f32, en: bool, font: u8, count: usize) -> usize {
    const GAP: f32 = 8.;
    // Budget both icons, the full localized title and horizontal padding.
    let min_width = (if en { 158. } else { 142. }) + f32::from(font.saturating_sub(14)) * 5.;
    let fits = |n: usize| inner >= n as f32 * (min_width + GAP) - GAP;
    if fits(count) {
        count
    } else if count == 5 && fits(3) {
        3
    } else {
        2
    }
}

pub fn render(app: &JanusApp, window: &Window, cx: &mut Context<JanusApp>) -> AnyElement {
    let en = app.language == Language::English;
    let t = app.ui_tokens();
    let area = super::workspace_width(app, window);
    let wide = area >= 760.;
    let roomy = area >= 910.;
    let welcome_pad = if roomy { 28. } else { 18. };
    let word = |zh: &'static str, eg: &'static str| if en { eg } else { zh };
    let paths = app.plot_workspace.recent_paths();
    let no_recents = paths.is_empty() && app.input.recent.is_empty();
    let heading = if app.record_picker {
        word("选择记录会话", "Choose a recording session")
    } else if no_recents
        && !Route::ALL
            .into_iter()
            .filter(|r| r.is_device())
            .any(|r| !app.devices_ui.tabs(r.key(), app.language).is_empty())
    {
        word("欢迎使用 Janus", "Welcome to Janus")
    } else {
        word("欢迎回来", "Welcome back")
    };
    let section = |title: &'static str| {
        div()
            .min_w_0()
            .rounded_lg()
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.surface))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .pb_3()
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .child(title),
            )
    };
    let mut pane = div()
        .id("welcome")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .p_3()
        .gap_4();
    // Keep the example above wrapped shortcut rows on short or narrow windows.
    let compact_example = !wide || window.viewport_size().height < px(650.);
    let mut example_link = (app.is_mock() && no_recents && !app.record_picker).then(|| {
        let open_example = |this: &mut JanusApp, cx: &mut Context<JanusApp>| {
            this.goto(Route::Plot);
            this.plot_workspace.open_example();
            cx.notify();
        };
        let example = word("示例记录", "Example waveform");
        div()
            .id("welcome-example")
            .role(Role::Button)
            .tab_index(0)
            .aria_label(example)
            .cursor_pointer()
            .rounded_md()
            .px_2()
            .py_1()
            .text_sm()
            .text_color(rgb(t.accent))
            .hover(move |s| s.bg(rgb(t.surface_hover)))
            .focus(move |s| s.bg(rgb(t.accent_soft)))
            .child(example)
            .on_click(cx.listener(move |this, _, _, cx| open_example(this, cx)))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                    open_example(this, cx);
                    cx.stop_propagation();
                }
            }))
    });
    let mut title = div()
        .text_2xl()
        .font_weight(FontWeight::SEMIBOLD)
        .child(heading);
    if compact_example && let Some(link) = example_link.take() {
        title = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .items_center()
            .justify_between()
            .child(title)
            .child(link);
    }
    let welcome = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap_2()
        .rounded_lg()
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .p(px(welcome_pad))
        .child(title)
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
                    if !app.is_mock() {
                        word(
                            "连接设备、查看协议或分析串口波形。",
                            "Connect a device, inspect protocols or plot UART data.",
                        )
                    } else {
                        word(
                            "连接设备、调试协议，或直接从 CSV 文件开始分析。",
                            "Connect a device, debug a protocol or analyze a CSV file.",
                        )
                    }
                }),
        );
    let mut shortcuts = div().flex().flex_col().flex_shrink_0().gap(px(8.)).mt_4();
    let routes = [
        Route::Uart,
        Route::Ble,
        Route::Tcp,
        Route::Mqtt,
        Route::Plot,
    ];
    let count = if app.record_picker { 4 } else { routes.len() };
    let columns = shortcut_columns(
        area - 2. * (12. + welcome_pad + 1.),
        en,
        app.service.settings().font_size(),
        count,
    );
    for group in routes[..count].chunks(columns) {
        let mut row = div().flex().flex_shrink_0().gap(px(8.));
        for &route in group {
            let label = match route {
                Route::Uart if wide || columns < count => word("串口 UART", "UART"),
                Route::Uart => "UART",
                Route::Ble if wide || columns < count => word("蓝牙 BLE", "BLE"),
                Route::Ble => "BLE",
                Route::Tcp => "TCP",
                Route::Mqtt => "MQTT",
                Route::Plot if !app.is_mock() => word("绘图分析", "Plot analysis"),
                _ if wide || columns < count => word("导入 CSV", "Import CSV"),
                _ => "CSV",
            };
            let accessible = if route == Route::Plot && app.is_mock() {
                word("导入 CSV", "Import CSV").to_owned()
            } else {
                route.pinned(app.language)
            };
            let glyph = match route {
                Route::Plot if app.is_mock() => IconId::Csv,
                _ => route.icon(),
            };
            let open =
                move |this: &mut JanusApp, window: &mut Window, cx: &mut Context<JanusApp>| {
                    this.goto(route);
                    this.select_tab(None);
                    if route == Route::Plot && this.is_mock() {
                        this.plot_workspace.choose_csv(window, cx);
                    }
                    cx.notify();
                };
            row = row.child(
                div()
                    .id(("welcome", route as usize))
                    .role(Role::Button)
                    .min_w_0()
                    .flex_1()
                    .h(px(if roomy { 74. } else { 64. }))
                    .rounded_lg()
                    .bg(rgb(t.background))
                    .px(px(if roomy {
                        14.
                    } else if wide {
                        8.
                    } else {
                        5.
                    }))
                    .gap(px(if wide { 8. } else { 3. }))
                    .flex()
                    .items_center()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .focus(move |s| s.border_1().border_color(rgb(t.accent)))
                    .cursor_pointer()
                    .aria_label(accessible)
                    .tab_index(0)
                    .hover(move |s| s.bg(rgb(t.surface_hover)))
                    .on_click(cx.listener(move |this, _, window, cx| open(this, window, cx)))
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            open(this, window, cx);
                            cx.stop_propagation()
                        }
                    }))
                    .child(
                        Icon::new(glyph)
                            .size(px(if wide { 19. } else { 16. }))
                            .flex_shrink_0()
                            .text_color(rgb(t.accent)),
                    )
                    .child(div().flex_1().truncate().child(label))
                    .child(
                        Icon::new(IconId::Right)
                            .size(px(if wide { 14. } else { 12. }))
                            .flex_shrink_0()
                            .text_color(rgb(t.ink_muted)),
                    ),
            );
        }
        shortcuts = shortcuts.child(row);
    }
    pane = pane.child(welcome.child(shortcuts));
    let mut sessions = if app.record_picker {
        section(word("当前会话", "Open sessions"))
    } else {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .pt_2()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(t.ink_muted))
                    .child(word("继续会话", "Resume")),
            )
    }
    .when(app.preferences.has_artwork(Route::Home), |el| {
        el.bg(rgb(t.surface)).rounded_lg().p_2()
    })
    .flex_shrink_0();
    let mut count = 0;
    for route in Route::ALL.into_iter().filter(|r| r.is_device()) {
        let tabs = if !app.is_mock() && route == Route::Uart {
            app.live_configs
                .iter()
                .map(|(&id, p)| (id, p.port_name.clone()))
                .collect()
        } else {
            app.devices_ui.tabs(route.key(), app.language)
        };
        for (id, label) in tabs {
            let record = app.record_picker;
            sessions = sessions.child(crate::components::title_bar::action(
                format!("resume-{}-{id}", route.key()),
                format!("{} · {label}", route.title(app.language)),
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
    if count == 0 && app.record_picker {
        sessions = sessions.child(div().text_sm().text_color(rgb(t.ink_muted)).child(word(
            "暂无会话，请先选择连接方式。",
            "No sessions yet. Choose a connection above.",
        )));
    }
    if app.record_picker {
        return pane
            .child(sessions)
            .child(crate::components::title_bar::action(
                "cancel-record-picker",
                word("返回工具箱", "Back to tools").into(),
                Route::Tools.icon(),
                true,
                false,
                t,
                cx.listener(|this, _, _, cx| {
                    this.goto(Route::Tools);
                    cx.notify();
                }),
            ))
            .into_any_element();
    }
    // Reuse one keyboard-accessible list row for MRU and common actions.
    let row = |id: String, glyph: IconId, name: String, detail: String| {
        div()
            .id(id)
            .role(Role::Button)
            .tab_index(0)
            .aria_label(format!("{name} · {detail}"))
            .cursor_pointer()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap_3()
            .px_1()
            .h(px(if roomy { 62. } else { 53. }))
            .border_b_1()
            .border_color(rgb(t.line))
            .hover(move |s| s.bg(rgb(t.surface_hover)))
            .focus(move |s| s.bg(rgb(t.accent_soft)))
            .child(Icon::new(glyph).size(px(19.)).text_color(rgb(t.accent)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(rgb(t.ink_muted))
                            .child(detail),
                    ),
            )
            .child(
                Icon::new(IconId::Right)
                    .size(px(14.))
                    .text_color(rgb(t.ink_muted)),
            )
    };
    let mut recent = section(word("最近使用", "Recent in this session")).flex_1();
    if no_recents && (app.is_mock() || count == 0) {
        recent = recent.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .when(!compact_example, |body| body.justify_center())
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(word("暂无最近记录", "No recent items")),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(t.ink_muted))
                        .child(if app.is_mock() {
                            word(
                                "打开文件或创建连接后，可从这里继续。",
                                "Open a file or connect a device to continue here later.",
                            )
                        } else {
                            word(
                                "创建连接后，可从这里继续。",
                                "Connect a device to continue here later.",
                            )
                        }),
                )
                .children(example_link),
        );
    }
    for (i, path) in paths.into_iter().take(4).enumerate() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let dir = path
            .parent()
            .and_then(|p| p.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        let detail = if dir.is_empty() {
            word("CSV 分析", "CSV analysis").to_owned()
        } else {
            format!("{} · {dir}", word("CSV 分析", "CSV analysis"))
        };
        let name = name.into_owned();
        let open = move |this: &mut JanusApp, window: &mut Window, cx: &mut Context<JanusApp>| {
            this.goto(Route::Plot);
            this.plot_workspace.reopen(path.clone(), window, cx);
            cx.notify();
        };
        let key_open = open.clone();
        recent = recent.child(
            row(format!("recent-csv-{i}"), IconId::Csv, name, detail)
                .on_click(cx.listener(move |this, _, window, cx| open(this, window, cx)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                    if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                        key_open(this, window, cx);
                        cx.stop_propagation()
                    }
                })),
        );
    }
    for (i, (route, target)) in app.input.recent.iter().cloned().enumerate() {
        let detail = format!(
            "{} · {}",
            route.title(app.language),
            word("回填连接目标，不自动连接", "Prefill only, no connection")
        );
        let item = row(
            format!("recent-session-{i}"),
            route.icon(),
            target.clone(),
            detail,
        );
        let prefill = move |this: &mut JanusApp, cx: &mut Context<JanusApp>| {
            this.goto(route);
            this.devices_ui.prefill(route.key(), &target);
            cx.notify();
        };
        let key_prefill = prefill.clone();
        recent = recent.child(
            item.on_click(cx.listener(move |this, _, _, cx| prefill(this, cx)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                    if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                        key_prefill(this, cx);
                        cx.stop_propagation()
                    }
                })),
        );
    }
    if count > 0 {
        recent = recent.child(div().flex_1()).child(sessions);
    }
    let mut shortcuts = section(word("常用功能", "Quick access"))
        .w(px((area * 0.40).max(244.)))
        .flex_shrink_0();
    for (route, glyph, name, detail) in [
        (
            Route::Protocols,
            IconId::Protocols,
            word("协议管理", "Protocols"),
            if app.is_mock() {
                word("配置字段与端口绑定", "Fields and port bindings")
            } else {
                word("查看当前协议绑定", "Inspect current bindings")
            },
        ),
        (
            Route::Plot,
            IconId::Plot,
            word("绘图分析", "Plot analysis"),
            if app.is_mock() {
                word("CSV 文件或协议数据", "CSV or protocol data")
            } else {
                word("串口协议数据", "UART protocol data")
            },
        ),
        (
            Route::Tools,
            IconId::Tools,
            word("工具箱", "Toolbox"),
            word("转换、计算与校验", "Convert, calculate and verify"),
        ),
        (
            Route::Settings,
            IconId::Settings,
            word("设置", "Settings"),
            word("调整外观和使用偏好", "Appearance and preferences"),
        ),
    ] {
        shortcuts = shortcuts.child(
            row(
                format!("quick-{}", route.key()),
                glyph,
                name.to_owned(),
                detail.to_owned(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.goto(route);
                cx.notify()
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                    this.goto(route);
                    cx.notify();
                    cx.stop_propagation()
                }
            })),
        );
    }
    pane = pane.child(
        div()
            .flex()
            .flex_shrink_0()
            .gap_3()
            .child(recent)
            .child(shortcuts),
    );
    pane.into_any_element()
}

#[cfg(test)]
mod layout_tests {
    use super::shortcut_columns;
    #[test]
    fn shortcuts_wrap_by_available_card_width() {
        assert_eq!(shortcut_columns(580., false, 14, 5), 3);
        assert_eq!(shortcut_columns(480., true, 14, 5), 2);
        assert_eq!(shortcut_columns(744., false, 14, 5), 5);
        assert_eq!(shortcut_columns(744., true, 14, 5), 3);
        assert_eq!(shortcut_columns(744., false, 20, 5), 3);
        assert_eq!(shortcut_columns(960., true, 14, 5), 5);
        assert_eq!(shortcut_columns(580., true, 14, 4), 2);
    }
}
