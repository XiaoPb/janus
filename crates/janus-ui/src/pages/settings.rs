//! One persistent settings tab. Changes are staged until explicitly applied.
mod preferences;
mod sharing;
mod storage;
use super::PageContext;
use crate::{
    JanusApp, Route,
    ui::{Tokens, card, kv_row},
};
use gpui_kit::{
    base::{
        Disableable,
        input::{InputEvent, InputState},
    },
    component::{
        button::{Button, ButtonVariants},
        input::Input,
    },
    *,
};
use janus_services::{Language as AppLanguage, ThemeMode};
use preferences::{Drafts, MemoryOnly, SECTIONS, Section, Section::*, Values, diagnostic};

#[derive(Default)]
pub struct Preferences {
    state: Drafts,
    revision: u64,
    path: Option<Entity<InputState>>,
    advanced: bool,
    summary: bool,
    transfer: Option<&'static str>,
    license: bool,
    sharing: sharing::Preview,
}
impl Values {
    pub fn theme_mode(&self) -> ThemeMode {
        match self.theme {
            1 => ThemeMode::Light,
            2 => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }
    pub fn language(&self) -> AppLanguage {
        if self.english {
            AppLanguage::English
        } else {
            AppLanguage::SimplifiedChinese
        }
    }
    pub fn accent_rgb(&self) -> u32 {
        [0x1265d7, 0x00765f, 0x7248c7, 0xb34d06][self.accent]
    }
}
impl Preferences {
    pub fn load_local() -> Self {
        let mut prefs = Self::default();
        match storage::location().and_then(|path| storage::read(&path)) {
            Ok(Some(snap)) => {
                prefs.revision = snap.revision;
                prefs.state.draft = snap.values.clone();
                prefs.state.applied = snap.values;
            }
            Ok(None) => {}
            Err(msg) => prefs.state.note = Some(msg),
        }
        prefs
    }

    pub fn applied(&self) -> &Values {
        &self.state.applied
    }
    pub(crate) fn smoke_select_category(&mut self, index: usize) -> bool {
        let Some(section) = SECTIONS.get(index) else {
            return false;
        };
        self.state.section = *section;
        self.sharing.open = *section == Storage;
        true
    }
}

fn change(
    id: &'static str,
    label: impl Into<SharedString>,
    cx: &mut Context<JanusApp>,
    f: impl Fn(&mut Values) + 'static,
) -> Button {
    Button::new(id)
        .label(label)
        .outline()
        .on_click(cx.listener(move |this, _, _, cx| {
            let state = &mut this.preferences.state;
            f(&mut state.draft);
            state.note = None;
            cx.notify();
        }))
}
fn select(this: &mut JanusApp, section: Section, cx: &mut Context<JanusApp>) {
    this.preferences.state.section = section;
    this.preferences.state.note = None;
    cx.notify();
}
fn apply(this: &mut JanusApp, cx: &mut Context<JanusApp>, persist: bool) {
    let p = &mut this.preferences;
    let s = &mut p.state;
    let dirty = s.dirty(s.section);
    let result = if persist {
        storage::location().and_then(|path| {
            let mut store = storage::LocalStore {
                path,
                revision: p.revision,
            };
            if dirty {
                s.apply(&mut store)?
            } else {
                store.save(&s.applied)?
            }
            p.revision = store.revision;
            Ok(())
        })
    } else {
        s.apply(&mut MemoryOnly)
    };
    if let Err(e) = result {
        s.note = Some(e);
        cx.notify();
        return;
    }
    s.note = Some(if persist {
        "已保存生效设置。其他分类的草稿未提交。"
    } else {
        "已应用于当前进程，未写入磁盘。"
    });
    if !dirty {
        cx.notify();
        return;
    }
    let v = s.applied.clone();
    match s.section {
        Appearance => {
            this.service.settings_mut().set_font_size(v.size);
            this.set_theme_mode(
                [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark][v.theme],
                cx,
            );
        }
        Language => this.set_language_choice(
            if v.english {
                AppLanguage::English
            } else {
                AppLanguage::SimplifiedChinese
            },
            cx,
        ),
        Storage => this.service.settings_mut().set_data_path(v.path),
        _ => {}
    }
    cx.notify();
}
fn editor(this: &mut JanusApp, window: &mut Window, cx: &mut Context<JanusApp>) {
    let value = this.preferences.state.draft.path.clone();
    let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
    cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| {
        if matches!(event, InputEvent::Change) && this.preferences.path.as_ref() == Some(input) {
            this.preferences.state.draft.path = input.read(cx).value().to_string();
            this.preferences.state.note = None;
            cx.notify();
        }
    })
    .detach();
    this.preferences.path = Some(input);
    cx.notify();
}
fn row(t: &Tokens, title: &'static str, controls: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .py_1()
        .border_b_1()
        .border_color(rgb(t.line))
        .child(div().text_sm().child(title))
        .child(controls)
}
fn note(t: &Tokens, s: impl Into<SharedString>) -> Div {
    let text: SharedString = s.into();
    div().text_sm().text_color(rgb(t.ink_muted)).child(text)
}
// GPUI builders allocate sizeable temporaries in an unoptimized Windows
// build. Keep the eight independent branches out of the shell's stack frame.
#[inline(never)]
fn render_section(f: impl FnOnce() -> Div) -> Div {
    f()
}

pub fn render(context: &PageContext<'_>, cx: &mut Context<JanusApp>) -> AnyElement {
    let t = &Tokens::for_theme(context.theme);
    let prefs = context.preferences;
    let state = &prefs.state;
    let v = &state.draft;
    let section = state.section;
    let mut nav = div().flex().flex_col().gap_1().w(px(154.)).flex_shrink_0();
    for (i, s) in SECTIONS.into_iter().enumerate() {
        let label = format!("{}{}", s.title(), if state.dirty(s) { " •" } else { "" });
        let b = Button::new(("preference", i))
            .label(label)
            .on_click(cx.listener(move |this, _, _, cx| select(this, s, cx)));
        nav = nav.child(if section == s { b.primary() } else { b.ghost() });
    }
    let mut body = div().flex().flex_col().gap_2();
    let mut head = div()
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_xl().child(section.title()));
    let editable = !matches!(section, About | Shortcuts);
    if editable {
        head = head.child(
            Button::new("reset-section")
                .label("重置此页")
                .outline()
                .on_click(cx.listener(|this, _, _, cx| {
                    let p = &mut this.preferences;
                    p.state.reset();
                    if p.state.section == Storage {
                        p.path = None
                    }
                    cx.notify();
                })),
        );
    }
    macro_rules! cycle{($field:ident,$title:literal,[$($val:expr),+])=>{{
 let items=[$($val),+];let n=items.len();
 body=body.child(row(t,$title,change(stringify!($field),format!("{}  ›",items[v.$field]),cx,move|d|d.$field=(d.$field+1)%n)));
 }}}
    macro_rules! pair {
        ($field:ident,$title:literal,$on:literal,$off:literal) => {{
            body = body.child(row(
                t,
                $title,
                change(
                    stringify!($field),
                    if v.$field { $on } else { $off },
                    cx,
                    |d| d.$field = !d.$field,
                ),
            ));
        }};
    }
    macro_rules! step {
        ($field:ident,$title:literal,$min:expr,$max:expr,$step:expr) => {{
            let a = change(concat!(stringify!($field), "-"), "−", cx, |d| {
                d.$field = d.$field.saturating_sub($step).max($min)
            })
            .disabled(v.$field <= $min);
            let b = change(concat!(stringify!($field), "+"), "+", cx, |d| {
                d.$field = d.$field.saturating_add($step).min($max)
            })
            .disabled(v.$field >= $max);
            body = body.child(row(
                t,
                $title,
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(a)
                    .child(v.$field.to_string())
                    .child(b),
            ));
        }};
    }
    let body =
        match section {
            Appearance => {
                render_section(|| {
                    let mut preview = div().flex().gap_2();
                    for (i, title) in ["跟随系统", "浅色", "深色"].into_iter().enumerate() {
                        let dark = i == 2 || (i == 0 && context.theme == ThemeMode::Dark);
                        let b = Button::new(("scheme", i))
                            .label(title)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.preferences.state.draft.theme = i;
                                this.preferences.state.note = None;
                                cx.notify()
                            }));
                        preview =
                            preview.child(
                                div()
                                    .flex_1()
                                    .p_2()
                                    .rounded_md()
                                    .bg(rgb(if dark { 0x202935 } else { 0xeff3f9 }))
                                    .child(div().h(px(5.)).rounded_md().mb_2().bg(rgb([
                                        0x1265d7, 0x00765f, 0x7248c7, 0xb34d06,
                                    ][v.accent])))
                                    .child(if i == v.theme {
                                        b.primary()
                                    } else {
                                        b.outline()
                                    }),
                            );
                    }
                    body = body.child(preview);
                    cycle!(accent, "强调色", ["蓝色", "青绿", "紫色", "琥珀"]);
                    step!(size, "界面字号 · px", 10, 24, 1);
                    pair!(compact, "密度", "紧凑", "舒适");
                    body = body
                        .child(
                            div()
                                .text_size(px(v.size as f32))
                                .child("Janus   012345   字号预览"),
                        )
                        .child(
                            Button::new("advanced-theme")
                                .label(if prefs.advanced {
                                    "收起主题与材质"
                                } else {
                                    "主题与材质…"
                                })
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preferences.advanced = !this.preferences.advanced;
                                    cx.notify()
                                })),
                        );
                    if prefs.advanced {
                        cycle!(material, "材质", ["纯色", "Mica", "Acrylic"]);
                        pair!(reduce, "减弱动画", "开启", "关闭");
                        pair!(contrast, "高对比", "开启", "关闭");
                        body = body.child(note(
                            t,
                            "当前使用纯色回退。强调色、密度和辅助选项仅保留预览偏好。",
                        ));
                    }
                    body
                })
            }
            Language => render_section(|| {
                pair!(english, "显示语言", "English", "简体中文");
                pair!(utc, "时区", "UTC", "本地");
                pair!(slash, "日期", "YYYY/MM/DD", "YYYY-MM-DD");
                pair!(twelve, "小时制", "12 小时", "24 小时");
                pair!(millis, "精度", "毫秒", "秒");
                body = body
                    .child(kv_row(
                        t,
                        if v.english { "Preview" } else { "格式预览" },
                        v.example(),
                    ))
                    .child(note(t, "仅改变显示，不改采集时间或原始文件。"));
                body
            }),
            Terminal => render_section(|| {
                cycle!(font, "等宽字体", ["Cascadia Mono", "Consolas", "系统等宽"]);
                step!(terminal_size, "终端字号 · px", 10, 24, 1);
                pair!(hex, "显示方式", "HEX", "文本");
                cycle!(ending, "文本发送行尾", ["LF", "CRLF", "无"]);
                pair!(timestamp, "时间戳", "显示", "隐藏");
                pair!(wrap, "显示换行", "开启", "关闭");
                pair!(scroll, "自动滚动", "开启", "关闭");
                body = body.child(note(
                    t,
                    "仅作新会话默认值。字体不可用时回退系统等宽；换行不改发送内容。",
                ));
                body
            }),
            Connection => render_section(|| {
                body = body.child(row(
                    t,
                    "UART 波特率",
                    change("baud", v.baud.to_string(), cx, |d| {
                        d.baud = match d.baud {
                            115200 => 230400,
                            230400 => 9600,
                            _ => 115200,
                        }
                    }),
                ));
                cycle!(frame, "数据 / 校验 / 停止", ["8N1", "8E1", "8O1"]);
                cycle!(flow, "流控", ["无", "RTS/CTS", "XON/XOFF"]);
                step!(ble, "BLE 扫描 · 秒", 1, 60, 1);
                step!(tcp, "TCP 超时 · 秒", 1, 120, 1);
                step!(mqtt, "MQTT Keep Alive · 秒", 5, 600, 5);
                body = body.child(note(t, "不改现有连接，不保存凭据。新会话需由适配器复核。"));
                body
            }),
            Plot => render_section(|| {
                pair!(header, "CSV 表头", "有", "无");
                step!(skip, "跳过行数", 0, 10000, 1);
                pair!(stats, "显示统计", "开启", "关闭");
                pair!(linked, "X 窗口", "联动", "独立");
                step!(window, "实时窗口 · 秒", 1, 3600, 1);
                body = body.child(note(
                    t,
                    "供新图和导入预览使用，不覆盖已有列映射、偏移或当前视窗。",
                ));
                body
            }),
            Storage => render_section(|| {
                body = body.child(if let Some(input) = prefs.path.as_ref() {
                    row(
                        t,
                        "记录目录",
                        div()
                            .w(px(330.))
                            .child(Input::new(input).aria_label("记录目录")),
                    )
                } else {
                    row(
                        t,
                        "记录目录",
                        Button::new("path")
                            .label(v.path.clone())
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| editor(this, window, cx))),
                    )
                });
                step!(lines, "显示预算 · 行", 500, 100000, 500);
                step!(mib, "分段大小 · MiB", 16, 1024, 16);
                pair!(raw, "原始记录", "☑ 预选", "☐ 未预选");
                pair!(text, "UTF-8 文本", "☑ 预选", "☐ 未预选");
                body = body.child(note(
                    t,
                    "只校验路径格式，不访问磁盘。预选不会启动录制或移动已有记录。",
                ));
                body.child(sharing::panel(t, &prefs.sharing, cx))
            }),
            Shortcuts => render_section(|| {
                for (key, action) in [
                    ("Enter", "终端输入 · 提交单行"),
                    ("Shift + Enter", "终端输入 · 插入换行"),
                    ("Shift + 拖动", "绘图 · 区间测量"),
                    ("Ctrl + Z", "绘图 · 撤销视窗"),
                    ("Esc", "对话框 · 取消"),
                ] {
                    body = body.child(kv_row(t, key, action));
                }
                body = body.child(note(
                    t,
                    "只读设计映射，部分尚未接入。输入法和弹窗优先，不在本页注册快捷键。",
                ));
                body
            }),
            About => render_section(|| {
                let summary = diagnostic(
                    env!("CARGO_PKG_VERSION"),
                    std::env::consts::OS,
                    context.mock(),
                );
                body =
                    body.child(kv_row(t, "Janus", summary.clone()))
                        .child(kv_row(t, "更新服务", "未接入，无法判断是否最新"))
                        .child(kv_row(
                            t,
                            "设置文件",
                            if prefs.revision == 0 {
                                "尚未载入或保存".to_owned()
                            } else {
                                format!("本地偏好 · 修订 {}", prefs.revision)
                            },
                        ))
                        .child(
                            Button::new("about-data")
                                .label("查看记录目录")
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| select(this, Storage, cx))),
                        )
                        .child(Button::new("home").label("打开欢迎页").outline().on_click(
                            cx.listener(|this, _, _, cx| {
                                this.goto(Route::Home);
                                cx.notify()
                            }),
                        ))
                        .child(
                            Button::new("diagnostics")
                                .label("诊断摘要")
                                .outline()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.preferences.summary = !this.preferences.summary;
                                    this.preferences.transfer = None;
                                    cx.notify()
                                })),
                        );
                if prefs.summary {
                    body = body
                        .child(note(t, summary.clone()))
                        .child(note(
                            t,
                            "只在你点击后将上方摘要交给系统剪贴板，不发送消息。",
                        ))
                        .child(
                            Button::new("copy-diagnostics")
                                .label("复制诊断摘要")
                                .outline()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    // This is a user-initiated write, not part of startup,
                                    // render smoke, or the in-memory diagnostics tests.
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        summary.clone(),
                                    ));
                                    this.preferences.transfer = Some("已请求系统复制。");
                                    cx.notify();
                                })),
                        );
                    if let Some(status) = prefs.transfer {
                        body = body.child(note(t, status));
                    }
                }
                body = body.child(
                    Button::new("license")
                        .label("Apache-2.0 · 查看许可")
                        .outline()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.preferences.license = !this.preferences.license;
                            cx.notify()
                        })),
                );
                if prefs.license {
                    body = body.child(note(t, include_str!("../../../../LICENSE")));
                }
                body
            }),
        };
    let mut content = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_3()
        .child(head)
        .child(card(t, None, body.into_any_element()));
    if editable {
        let dirty = state.dirty(section);
        let result = state.draft.validate(section);
        let message = result.err().or(state.note).unwrap_or(if dirty {
            "本页有未应用的更改。"
        } else {
            "应用仅本次有效。保存会提交本页并持久化所有生效值。"
        });
        content = content.child(note(t, message)).child(
            div()
                .flex()
                .justify_end()
                .gap_2()
                .child(
                    Button::new("discard")
                        .label("放弃更改")
                        .outline()
                        .disabled(!dirty)
                        .on_click(cx.listener(|this, _, _, cx| {
                            let p = &mut this.preferences;
                            p.state.discard();
                            if p.state.section == Storage {
                                p.path = None
                            }
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("save-prefs")
                        .label("保存到本机")
                        .outline()
                        .disabled(result.is_err())
                        .on_click(cx.listener(|this, _, _, cx| apply(this, cx, true))),
                )
                .child(
                    Button::new("apply")
                        .label("应用")
                        .primary()
                        .disabled(!dirty || result.is_err())
                        .on_click(cx.listener(|this, _, _, cx| apply(this, cx, false))),
                ),
        );
    }
    div()
        .flex()
        .gap_4()
        .items_start()
        .child(nav)
        .child(content)
        .into_any_element()
}
