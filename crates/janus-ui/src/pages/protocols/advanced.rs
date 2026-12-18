//! Shared form controls for simple log payload extraction.
use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Prefix {
    #[default]
    None,
    Literal,
    Regex,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Options {
    pub(super) named: bool,
    pub(super) prefix: Prefix,
    pub(super) parameter: String,
}

impl Options {
    pub(super) fn selector(&self) -> PayloadSelector {
        match self.prefix {
            Prefix::None => PayloadSelector::Whole,
            Prefix::Literal => PayloadSelector::AfterLiteral(self.parameter.clone()),
            Prefix::Regex => PayloadSelector::RegexCapture(self.parameter.clone()),
        }
    }
}

pub(super) fn supported(id: &str) -> bool {
    matches!(
        id,
        "line-delimited" | "plain-text" | "wave-text" | "json-lines"
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn controls(
    mut controls: Div,
    id: &'static str,
    scope: &'static str,
    named: bool,
    prefix: Prefix,
    parameter: &Entity<InputState>,
    lang: Language,
    t: Tokens,
    cx: &mut Context<JanusApp>,
    set_named: impl Fn(&mut JanusApp, bool) + 'static,
    set_prefix: impl Fn(&mut JanusApp, Prefix) + 'static,
) -> Div {
    if !supported(id) {
        return controls;
    }
    let w = |zh, en| wf(lang, zh, en);
    if id == "line-delimited" {
        let label = w("分隔格式", "Delimited format");
        controls = controls.child(labeled(
            label,
            select(
                format!("{scope}-delimited-format"),
                label,
                "",
                Some(named),
                vec![
                    (false, w("按列", "By column").to_owned()),
                    (true, w("按字段名", "By field name").to_owned()),
                ],
                move |app, named, _, cx| {
                    set_named(app, named);
                    cx.notify();
                },
                cx,
            ),
            t,
        ));
    }
    let label = w("前缀处理", "Log prefix");
    controls = controls.child(labeled(
        label,
        select(
            format!("{scope}-prefix-mode"),
            label,
            "",
            Some(prefix),
            vec![
                (Prefix::None, w("整行", "Whole line").to_owned()),
                (Prefix::Literal, w("标记之后", "After marker").to_owned()),
                (Prefix::Regex, w("正则捕获", "Regex capture").to_owned()),
            ],
            move |app, prefix, _, cx| {
                set_prefix(app, prefix);
                cx.notify();
            },
            cx,
        ),
        t,
    ));
    let label = match prefix {
        Prefix::None => return controls,
        Prefix::Literal => w("前缀标记", "Prefix marker"),
        Prefix::Regex => w("载荷正则", "Payload pattern"),
    };
    controls.child(labeled(
        label,
        regular_input(parameter).aria_label(label),
        t,
    ))
}
