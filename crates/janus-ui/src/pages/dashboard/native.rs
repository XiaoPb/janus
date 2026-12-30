//! Offscreen GPUI geometry through the full shell. Not a compositor test.
use super::*;
use gpui_kit::{App, Bounds, Entity, Pixels};
use janus_services::{ThemeMode, dashboard::Group};
use std::{cell::RefCell, rc::Rc};
type Boxes = Vec<Bounds<Pixels>>;
#[derive(Clone, Default)]
pub(super) struct Probe {
    main: Rc<RefCell<Boxes>>,
    bar: Rc<RefCell<Boxes>>,
}
impl Probe {
    pub fn observe(&self, bar: bool, d: Div) -> Div {
        let out = if bar {
            self.bar.clone()
        } else {
            self.main.clone()
        };
        d.on_children_prepainted(move |b, _, _| *out.borrow_mut() = b.to_vec())
    }
}
#[gpui_kit::test]
fn dashboard_material_language_and_panel_geometry(cx: &mut gpui_kit::TestAppContext) {
    use janus_services::{AppService, ServiceMode};
    cx.update(|cx| gpui_kit::init(cx));
    let (app, v) = cx.add_window_view(|win, cx| {
        JanusApp::new(
            win,
            cx,
            AppService::with_mode(ServiceMode::Mock),
            crate::pages::settings::Preferences::fixture(),
        )
    });
    for (width, height) in [
        (1920., 1080.),
        (1540., 950.),
        (1024., 721.),
        (880., 560.),
        (760., 720.),
    ] {
        v.simulate_resize(gpui_kit::size(px(width), px(height)));
        v.update(|win, cx| check(&app, win, cx, width, height));
    }
}
fn check(app: &Entity<JanusApp>, win: &mut Window, cx: &mut App, width: f32, height: f32) {
    let probe = Probe::default();
    app.update(cx, |a, cx| {
        assert!(a.is_mock());
        a.layout_probe = Some(crate::state::layout::LayoutProbe::new(width, height));
        a.dashboard = Workspace::default();
        a.goto(crate::Route::Dashboard);
        a.dashboard.probe = Some(probe.clone());
        cx.notify()
    });
    let draw = |win: &mut Window, cx: &mut App| {
        win.refresh();
        win.draw(cx).clear(cx);
        let boxes = probe.main.borrow();
        assert!(
            !boxes.is_empty()
                && boxes
                    .iter()
                    .all(|b| b.size.width > px(0.) && b.size.height > px(0.)),
            "{boxes:?}"
        );
        let controls = probe.bar.borrow();
        assert!(controls.len() >= 7, "{controls:?}");
        let top = controls[0].top();
        let mut lines = 1;
        for pair in controls.windows(2) {
            assert!(
                pair[1].top() >= top && pair[1].top() >= pair[0].top(),
                "toolbar order {controls:?}"
            );
            if pair[1].top() > pair[0].top() + px(space::HAIRLINE) {
                lines += 1
            } else {
                assert!(
                    pair[0].right() <= pair[1].left() + px(space::HAIRLINE),
                    "toolbar overlap {controls:?}"
                )
            }
        }
        (boxes.len(), lines)
    };
    assert_eq!(draw(win, cx).0, 1);
    let original = app.update(cx, |a, cx| {
        let w = &mut a.dashboard;
        w.doc.slots.push(Slot {
            id: 1,
            protocol: "justfloat".into(),
            protocol_version: Some(1),
            label: "S1".into(),
            max_age_ms: None,
        });
        for (i, kind) in [Kind::Trend, Kind::Stats, Kind::Table]
            .into_iter()
            .enumerate()
        {
            w.doc.append(
                1,
                1,
                &Card {
                    group: Group::Generic,
                    source: fields::Source::Signal(format!("CH{}", i + 1)),
                    kind,
                    span: 8,
                },
            );
        }
        w.selected = Some(1);
        w.section = 1;
        cx.notify();
        w.doc.clone()
    });
    for material in 0..crate::theme::material::PICKER.len() {
        app.update(cx, |a, _| {
            assert!(a.preferences.stage_material(material, false, false))
        });
        for lang in [
            Language::SimplifiedChinese,
            Language::English,
            Language::SimplifiedChinese,
        ] {
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                app.update(cx, |a, cx| {
                    a.set_language_choice(lang, cx);
                    a.set_theme_mode(mode, cx)
                });
                for (edit, l, r) in [
                    (false, false, false),
                    (true, false, false),
                    (true, true, false),
                    (true, true, true),
                    (true, false, true),
                    (false, false, false),
                ] {
                    let expected = app.update(cx, |a, cx| {
                        let content = super::super::workspace_width(a, win) - 2. * space::MD;
                        let w = &mut a.dashboard;
                        if !edit {
                            w.finish_edit()
                        } else {
                            w.editing = true;
                            w.left = l;
                            w.right = r;
                            w.last_right = r;
                        }
                        let (left, right, _) = w.panels(content);
                        assert_eq!(w.doc, original);
                        cx.notify();
                        1 + usize::from(left) + usize::from(right)
                    });
                    let (panes, lines) = draw(win, cx);
                    assert_eq!(panes, expected);
                    assert_eq!(app.read(cx).language, lang);
                    assert_eq!(app.read(cx).dashboard.doc, original);
                    assert!(lines > 0);
                }
            }
        }
        // High contrast deliberately resolves unsupported translucency to Solid.
        // This verifies the dashboard shell stays usable after that fallback,
        // not that a particular OS compositor provides native transparency.
        app.update(cx, |a, _| {
            assert!(a.preferences.stage_material(material, true, false))
        });
        for (lang, mode) in [
            (Language::SimplifiedChinese, ThemeMode::Light),
            (Language::English, ThemeMode::Dark),
        ] {
            app.update(cx, |a, cx| {
                a.set_language_choice(lang, cx);
                a.set_theme_mode(mode, cx);
                a.dashboard.finish_edit();
                cx.notify();
            });
            assert_eq!(draw(win, cx).0, 1);
            assert_eq!(app.read(cx).language, lang);
            assert_eq!(app.read(cx).dashboard.doc, original);
        }
    }
}
