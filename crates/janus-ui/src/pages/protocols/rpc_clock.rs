use super::*;
use gpui_kit::component::{
    date_picker::{DatePicker, DatePickerEvent, DatePickerState},
    time_field::TimePrecision,
};

const CLOCK_MIN_WIDTH: f32 = 205.;

pub(super) fn init(
    tab: &mut Tab,
    r: &'static CommandRow,
    win: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let id = tab.id;
    let binding = tab.lease.binding;
    tab.queries.clocks.entry(r.id.clone()).or_insert_with(|| {
        let picker =
            cx.new(|cx| DatePickerState::new(win, cx).time_precision(TimePrecision::Second));
        cx.subscribe(&picker, move |app, _, _: &DatePickerEvent, cx| {
            if let Some(tab) = app
                .protocol_panel
                .live
                .desk
                .lookup(id)
                .filter(|t| t.lease.binding == binding)
            {
                tab.queries.reset();
                cx.notify();
            }
        })
        .detach();
        picker
    });
}
// None is intentionally dynamic. Never cache the instant when the tab is opened.
fn local_preview(selected: Option<&str>, now: jiff::Zoned, en: bool) -> String {
    let z = match selected {
        None => now,
        Some(s) => {
            let Ok(dt) = s.parse::<jiff::civil::DateTime>() else {
                return tr(en, "时间无效", "Invalid time");
            };
            let Ok(z) = now.time_zone().to_ambiguous_zoned(dt).unambiguous() else {
                return tr(
                    en,
                    "本地时间不存在或不唯一",
                    "Ambiguous or invalid local time",
                );
            };
            z
        }
    };
    format!("{} UTC{}", z.strftime("%Y-%m-%d %H:%M:%S"), z.offset())
}
pub(super) fn render(
    q: &Queries,
    r: &CommandRow,
    en: bool,
    t: Tokens,
    cx: &Context<JanusApp>,
) -> Div {
    let Some(state) = q.clocks.get(&r.id) else {
        return div();
    };
    let selected = state.read(cx).date_time().start().map(|v| v.to_string());
    let label = local_preview(selected.as_deref(), janus_core::time::local_now(), en);
    stack()
        .gap(px(space::XS))
        .min_w(px(CLOCK_MIN_WIDTH))
        .child(DatePicker::new(state).cleanable(true).placeholder(tr(
            en,
            "电脑当前时间",
            "Computer time",
        )))
        .child(hint(label, t))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_clock_rejects_dst_gap_and_fold_and_keeps_explicit_offset() {
        let berlin = jiff::tz::TimeZone::get("Europe/Berlin").unwrap();
        let reference = jiff::Timestamp::from_second(0).unwrap().to_zoned(berlin);
        for invalid in ["2026-03-29T02:30:00", "2026-10-25T02:30:00"] {
            assert_eq!(
                local_preview(Some(invalid), reference.clone(), true),
                "Ambiguous or invalid local time"
            );
        }
        assert_eq!(
            local_preview(Some("2026-03-29T03:30:00"), reference, true),
            "2026-03-29 03:30:00 UTC+02"
        );
    }

    #[test]
    fn empty_date_tracks_now_and_custom_date_does_not() {
        let a = jiff::Timestamp::from_second(0)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        let b = jiff::Timestamp::from_second(60)
            .unwrap()
            .to_zoned(jiff::tz::TimeZone::UTC);
        assert_ne!(
            local_preview(None, a.clone(), true),
            local_preview(None, b.clone(), true)
        );
        let selected = Some("2026-01-02T03:04:05");
        let fixed = local_preview(selected, a, true);
        assert!(fixed.starts_with("2026-01-02 03:04:05"));
        assert_eq!(fixed, local_preview(selected, b, true));
    }
}
