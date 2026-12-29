use super::*;
use gpui_kit::{MouseButton, TestAppContext, VisualTestContext, size};
use janus_services::{AppService, ServiceMode};
use std::net::TcpListener;

struct Probe(Entity<JanusApp>);

impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let board = self.0.update(cx, |app, cx| {
            app.protocol_panel
                .live
                .desk
                .current()
                .map(|tab| render(app, tab, Tokens::LIGHT, cx))
        });
        div().size_full().children(board)
    }
}

fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
    });
}

#[gpui_kit::test]
fn dashboard_drag_uses_actual_hitboxes_and_commits_only_on_release(cx: &mut TestAppContext) {
    cx.update(|cx| gpui_kit::init(cx));
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let (probe, visual) = cx.add_window_view(|win, cx| {
        let owner = cx.new(|cx| {
            JanusApp::new(
                win,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        });
        Probe(owner)
    });
    let owner = visual.update(|_, cx| probe.read(cx).0.clone());
    let peer = visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            app.service = AppService::new();
            app.goto(Route::Protocols);
            let id = app
                .service
                .connect_tcp(server.local_addr().unwrap())
                .unwrap();
            let (peer, _) = server.accept().unwrap();
            let binding = app
                .service
                .bind_protocol(app.service.stream_binding(id).unwrap(), "gh-rpc", 1, None)
                .unwrap();
            let lease = Lease::read(app, binding).unwrap();
            let desk = &mut app.protocol_panel.live.desk;
            desk.open(lease, None);
            let board = &mut desk.lookup(desk.current().unwrap().id).unwrap().board;
            board.feed = Feed::attach(&app.service, binding);
            board.editing = true;
            board.open_persistence(Some(dir.path()), binding.protocol.id);
            board.layout.cards = (0..3)
                .map(|i| Card {
                    group: Group::Rpc(Some(6)),
                    source: Source::Flag(i),
                    kind: Kind::Latest,
                    span: 8,
                })
                .collect();
            cx.notify();
            peer
        })
    });
    let state = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let board = &owner
                .read(cx)
                .protocol_panel
                .live
                .desk
                .current()
                .unwrap()
                .board;
            (
                board.layout.cards.clone(),
                board.layout.undo.len(),
                board.width.get(),
            )
        })
    };
    visual.simulate_resize(size(px(1200.), px(900.)));
    draw(visual);
    draw(visual);
    let (original, _, width) = state(visual);
    let drag = |cx: &mut VisualTestContext, from, to, before| {
        cx.simulate_mouse_move(from, None, Default::default());
        cx.simulate_mouse_down(from, MouseButton::Left, Default::default());
        cx.simulate_mouse_move(to, MouseButton::Left, Default::default());
        draw(cx);
        assert_eq!(state(cx), before);
        cx.simulate_mouse_up(to, MouseButton::Left, Default::default());
        draw(cx);
    };
    let from = visual.debug_bounds("card-move-0").unwrap().center();
    let to = visual.debug_bounds("card-move-2").unwrap().center();
    drag(visual, from, to, (original.clone(), 0, width));
    let moved = vec![
        original[1].clone(),
        original[2].clone(),
        original[0].clone(),
    ];
    assert_eq!(state(visual), (moved.clone(), 1, width));
    let grid = Grid::new(width, Columns::TwentyFour);
    let delta = px(grid.span(12) - grid.span(8));
    let from = visual.debug_bounds("card-size-0-true").unwrap().center();
    drag(
        visual,
        from,
        point(from.x - delta, from.y),
        (moved.clone(), 1, width),
    );
    assert_eq!(state(visual), (moved.clone(), 1, width));
    for (selector, dx) in [("card-size-1-true", -delta), ("card-size-0-false", delta)] {
        let before = state(visual);
        let from = visual.debug_bounds(selector).unwrap().center();
        let to = point(from.x + dx, from.y);
        drag(visual, from, to, before.clone());
        let (after, undo, _) = state(visual);
        assert_eq!(undo, before.1 + 1);
        assert_eq!(after[if dx > px(0.) { 0 } else { 1 }].span, 12);
    }
    visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            let desk = &mut app.protocol_panel.live.desk;
            let board = &mut desk.lookup(desk.current().unwrap().id).unwrap().board;
            board.edit(Edit::Undo);
            board.edit(Edit::Undo);
            cx.notify();
        })
    });
    assert_eq!(state(visual).0, moved);
    let mut saved = template::Persistence::open(dir.path(), "gh-rpc").unwrap();
    assert_eq!(saved.restore(&original).unwrap(), moved);
    visual.simulate_resize(size(px(460.), px(900.)));
    draw(visual);
    draw(visual);
    assert!(visual.debug_bounds("card-size-0-true").is_none());
    assert!(visual.debug_bounds("card-size-0-false").is_none());
    assert!(visual.debug_bounds("card-move-0").is_some());
    assert_eq!(state(visual).0, moved);
    drop(peer);
}

#[path = "soak.rs"]
mod soak;
