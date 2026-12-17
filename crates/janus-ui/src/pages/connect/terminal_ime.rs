//! Platform IME adapter for the focused terminal. No marked text or
//! replacement range ever becomes UART input without an explicit commit.
use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui_kit::{
    AnyWindowHandle, App, Bounds, ClipboardItem, FocusHandle, InputHandler, IntoElement,
    ParentElement, Pixels, Point, RenderOnce, Styled, Subscription, UTF16Selection, Window, canvas,
    div, fill, px, rgb,
};

use super::TerminalEncoding;

const WIRE_LIMIT: usize = 4096;
// Bound the native editing surface independently of the selected wire codec;
// a Unicode scalar may occupy up to four UTF-8 bytes here.
const LOCAL_LIMIT: usize = WIRE_LIMIT * 4;

pub(super) fn text_bytes(
    text: &str,
    encoding: TerminalEncoding,
) -> Option<Result<Vec<u8>, &'static str>> {
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    if text.len() > LOCAL_LIMIT {
        return Some(Err("单次发送最多 4096 字节"));
    }
    Some(encoding.encode(text).and_then(|bytes| {
        if bytes.len() > WIRE_LIMIT {
            Err("单次发送最多 4096 字节")
        } else {
            Ok(bytes)
        }
    }))
}

#[derive(Default)]
struct Preedit {
    text: String,
    selected: Range<usize>,
}

impl Preedit {
    fn len(&self) -> usize {
        self.text.encode_utf16().count()
    }

    fn byte_range(&self, units: Range<usize>) -> Option<Range<usize>> {
        if units.start > units.end {
            return None;
        }
        Some(utf16_boundary(&self.text, units.start)?..utf16_boundary(&self.text, units.end)?)
    }

    fn mark(
        &mut self,
        replacement: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
    ) -> bool {
        if text.is_empty() {
            return self.clear();
        }
        if text.len() > LOCAL_LIMIT || text.chars().any(char::is_control) {
            return self.clear();
        }
        let replacement = replacement.unwrap_or(0..self.len());
        let Some(bytes) = self.byte_range(replacement.clone()) else {
            return self.clear();
        };
        // Reject a malformed/oversized update as one unit, never truncate
        // preedit or convert it into something the user did not type.
        if self.text.len() - bytes.len() + text.len() > LOCAL_LIMIT {
            return self.clear();
        }
        let end = text.encode_utf16().count();
        let selected = selected
            .filter(|range| {
                range.start <= range.end
                    && utf16_boundary(text, range.start).is_some()
                    && utf16_boundary(text, range.end).is_some()
            })
            .unwrap_or(end..end);
        let selected = replacement.start + selected.start..replacement.start + selected.end;
        let changed = self.text[bytes.clone()] != *text || self.selected != selected;
        if changed {
            self.text.replace_range(bytes, text);
            self.selected = selected;
        }
        changed
    }

    fn finish(&mut self, replacement: Option<Range<usize>>, text: &str) -> (bool, bool) {
        let valid = replacement.is_none_or(|range| self.byte_range(range).is_some());
        let changed = self.clear();
        (
            changed,
            valid && !text.is_empty() && !text.chars().any(char::is_control),
        )
    }

    fn clear(&mut self) -> bool {
        let changed = !self.text.is_empty();
        self.text.clear();
        self.selected = 0..0;
        changed
    }
}

// Native editor offsets are UTF-16 units, while Rust string slicing must
// stay on UTF-8 boundaries. Reject an unchecked surrogate-half offset.
fn utf16_boundary(text: &str, index: usize) -> Option<usize> {
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        if units == index {
            return Some(byte);
        }
        units += ch.len_utf16();
        if units > index {
            return None;
        }
    }
    (units == index).then_some(text.len())
}

struct Ownership<K> {
    owner: Option<(K, Rc<()>)>,
    preedit: Preedit,
}

impl<K> Default for Ownership<K> {
    fn default() -> Self {
        Self {
            owner: None,
            preedit: Preedit::default(),
        }
    }
}

impl<K: Copy + PartialEq> Ownership<K> {
    fn claim(&mut self, key: K) -> Rc<()> {
        if let Some((current, stamp)) = &self.owner
            && *current == key
        {
            return stamp.clone();
        }
        self.preedit.clear();
        let stamp = Rc::new(());
        self.owner = Some((key, stamp.clone()));
        stamp
    }

    fn owns(&self, key: K, stamp: &Rc<()>) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|(current, active)| *current == key && Rc::ptr_eq(active, stamp))
    }

    fn retire(&mut self, key: K) -> bool {
        if self
            .owner
            .as_ref()
            .is_some_and(|(current, _)| *current == key)
        {
            self.owner = None;
            return self.preedit.clear();
        }
        false
    }
}

/// Store per screen incarnation, never in the parser, log or recording.
/// Repaints retain the same lease; activation in another window rolls it.
#[derive(Clone)]
pub(super) struct ImeState(Rc<RefCell<Ownership<AnyWindowHandle>>>);

impl Default for ImeState {
    fn default() -> Self {
        Self(Rc::new(RefCell::new(Ownership::default())))
    }
}

impl ImeState {
    pub(super) fn same_incarnation(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// Call on blur, window deactivation, or disposal of this exact surface.
    pub(super) fn retire(&self, window: AnyWindowHandle) -> bool {
        self.0.borrow_mut().retire(window)
    }

    pub(super) fn is_marked(&self, window: AnyWindowHandle) -> bool {
        let state = self.0.borrow();
        state.owner.as_ref().is_some_and(|(key, _)| *key == window)
            && !state.preedit.text.is_empty()
    }

    pub(super) fn marked(&self, window: AnyWindowHandle) -> Option<String> {
        let state = self.0.borrow();
        (state.owner.as_ref().is_some_and(|(key, _)| *key == window)
            && !state.preedit.text.is_empty())
        .then(|| state.preedit.text.clone())
    }

    /// GPUI requires registration in paint. The caret geometry is already
    /// in window coordinates; GPUI converts it to the native monitor/DPI.
    pub(super) fn register(
        &self,
        focus: &FocusHandle,
        caret: Bounds<Pixels>,
        hooks: &Hooks,
        window: &mut Window,
        cx: &App,
    ) {
        let origin = window.window_handle();
        if !focus.is_focused(window) || !(hooks.current)(window, cx) {
            self.retire(origin);
            return;
        }
        window.handle_input(focus, self.handler(focus, caret, hooks, origin), cx);
    }

    pub(super) fn handler(
        &self,
        focus: &FocusHandle,
        caret: Bounds<Pixels>,
        hooks: &Hooks,
        origin: AnyWindowHandle,
    ) -> impl InputHandler + use<> {
        NativeInput {
            state: self.clone(),
            focus: focus.clone(),
            origin,
            stamp: self.0.borrow_mut().claim(origin),
            caret,
            hooks: hooks.clone(),
        }
    }
}

type IsCurrent = dyn Fn(&Window, &App) -> bool;
type Commit = dyn Fn(&str, &mut Window, &mut App);

#[derive(Clone)]
pub(super) struct Hooks {
    current: Rc<IsCurrent>,
    commit: Rc<Commit>,
}

impl Hooks {
    pub(super) fn new(
        current: impl Fn(&Window, &App) -> bool + 'static,
        commit: impl Fn(&str, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            current: Rc::new(current),
            commit: Rc::new(commit),
        }
    }
}

struct FocusWatch {
    state: ImeState,
    window: AnyWindowHandle,
    _events: [Subscription; 3],
}
impl Drop for FocusWatch {
    fn drop(&mut self) {
        self.state.retire(self.window);
    }
}

#[derive(IntoElement)]
pub(super) struct Cursor {
    pub(super) state: ImeState,
    pub(super) focus: FocusHandle,
    pub(super) hooks: Hooks,
    pub(super) left: Pixels,
    pub(super) top: Pixels,
    pub(super) column: Pixels,
    pub(super) row: Pixels,
    pub(super) room: Pixels,
    pub(super) probe: Option<super::terminal_toolbar::Probe>,
}

impl RenderOnce for Cursor {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use crate::ui::design::terminal_surface as palette;

        let origin = window.window_handle();
        let retained = self.state.clone();
        let blur_state = self.state.clone();
        let inactive_state = self.state.clone();
        let focus = self.focus.clone();
        let tab_state = self.state.clone();
        let tab_focus = focus.clone();
        // These subscriptions follow the element's retained
        // lifetime, not its redraw frequency or the amount of received data.
        window.use_keyed_state(
            ("uart-ime-owner", Rc::as_ptr(&self.state.0) as usize),
            cx,
            |window, cx| {
                let blur = cx.on_blur(&focus, window, move |_, window, _| {
                    if blur_state.retire(origin) {
                        window.refresh();
                    }
                });
                let inactive = cx.observe_window_activation(window, move |_, window, _| {
                    if !window.is_window_active() && inactive_state.retire(origin) {
                        window.refresh();
                    }
                });
                // Kit's private Tab actions run before raw key capture.
                // Suppress traversal only during native composition in
                // this exact focused window; don't change normal Tab.
                let tab = cx.intercept_keystrokes(move |event, window, cx| {
                    let key = &event.keystroke;
                    if key.key == "tab"
                        && !key.modifiers.control
                        && !key.modifiers.alt
                        && !key.modifiers.platform
                        && !key.modifiers.function
                        && window.window_handle() == origin
                        && tab_focus.is_focused(window)
                        && tab_state.is_marked(origin)
                    {
                        cx.stop_propagation();
                    }
                });
                FocusWatch {
                    state: retained,
                    window: origin,
                    _events: [blur, inactive, tab],
                }
            },
        );

        let marked = (self.focus.is_focused(window) && window.is_window_active())
            .then(|| self.state.marked(origin))
            .flatten();
        let ink = canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                self.state
                    .register(&self.focus, bounds, &self.hooks, window, cx);
                let focused = self.focus.is_focused(window) && window.is_window_active();
                let height = px(palette::CURSOR_HEIGHT);
                let mut underline = bounds;
                underline.origin.y = bounds.bottom() - height;
                underline.size.height = height;
                if focused {
                    window.paint_quad(fill(underline, rgb(palette::CURSOR)));
                }
                super::terminal_toolbar::probe_terminal_cursor(
                    self.probe.as_ref(),
                    focused.then_some(underline),
                );
            },
        )
        .absolute()
        .left_0()
        .top_0()
        .w(self.column)
        .h(self.row);
        div()
            .absolute()
            .left(self.left)
            .top(self.top)
            .w(self.room)
            .h(self.row)
            .overflow_hidden()
            .children(marked.map(|text| {
                div()
                    .max_w_full()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .bg(rgb(palette::SELECTION))
                    .text_color(rgb(palette::CURSOR))
                    .underline()
                    .child(text)
            }))
            .child(ink)
    }
}

struct NativeInput {
    state: ImeState,
    focus: FocusHandle,
    origin: AnyWindowHandle,
    stamp: Rc<()>,
    caret: Bounds<Pixels>,
    hooks: Hooks,
}

impl NativeInput {
    fn current(&self, window: &Window, cx: &App) -> bool {
        self.origin == window.window_handle()
            && self.focus.is_focused(window)
            && self.state.0.borrow().owns(self.origin, &self.stamp)
            && (self.hooks.current)(window, cx)
    }

    fn clear_owned_mark(&self, window: &mut Window) {
        let changed = {
            let mut state = self.state.0.borrow_mut();
            state.owns(self.origin, &self.stamp) && state.preedit.clear()
        };
        if changed {
            window.refresh();
        }
    }
}

impl InputHandler for NativeInput {
    fn accepts_text_input(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.current(window, cx)
    }

    fn prefers_ime_for_printable_keys(&mut self, window: &mut Window, cx: &mut App) -> bool {
        self.current(window, cx)
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.current(window, cx).then(|| UTF16Selection {
            range: self.state.0.borrow().preedit.selected.clone(),
            reversed: false,
        })
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        if !self.current(window, cx) {
            return None;
        }
        let state = self.state.0.borrow();
        (!state.preedit.text.is_empty()).then(|| 0..state.preedit.len())
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        if !self.current(window, cx) {
            return None;
        }
        let state = self.state.0.borrow();
        let bytes = state.preedit.byte_range(range.clone())?;
        *adjusted_range = Some(range);
        Some(state.preedit.text[bytes].to_owned())
    }

    fn replace_text_in_range(
        &mut self,
        replacement: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        if !self.current(window, cx) {
            return;
        }
        let (changed, emit) = self.state.0.borrow_mut().preedit.finish(replacement, text);
        if changed {
            window.refresh();
        }
        // Windows reports a cancelled composition as empty replacement.
        // Two equal nonempty commit callbacks are two deliberate edits; do
        // not dedupe content. The key handler never sends printable text.
        if emit {
            (self.hooks.commit)(text, window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        replacement: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.current(window, cx)
            && self
                .state
                .0
                .borrow_mut()
                .preedit
                .mark(replacement, text, selected)
        {
            window.refresh();
        }
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        if self.current(window, cx) {
            self.clear_owned_mark(window);
        }
    }

    fn paste(&mut self, _item: ClipboardItem, _window: &mut Window, _cx: &mut App) {
        // Do not turn enabling native text entry into a new paste action.
        // An explicit terminal paste path can choose its own framing policy.
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        if !self.current(window, cx) {
            return None;
        }
        self.state.0.borrow().preedit.byte_range(range)?;
        Some(self.caret)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<usize> {
        // The RX grid is not an editable document.
        None
    }

    fn text_length_utf16(&mut self, window: &mut Window, cx: &mut App) -> Option<usize> {
        self.current(window, cx)
            .then(|| self.state.0.borrow().preedit.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preedit_obeys_utf16_ranges_and_keeps_local_cursor() {
        let mut preedit = Preedit::default();
        assert!(preedit.mark(None, "A🫧中", Some(3..3)));
        assert_eq!(preedit.len(), 4);
        assert_eq!(preedit.selected, 3..3);
        assert_eq!(&preedit.text[preedit.byte_range(1..3).unwrap()], "🫧");
        assert!(preedit.byte_range(1..2).is_none());
        assert!(preedit.mark(Some(1..3), "あ", Some(1..1)));
        assert_eq!(preedit.text, "Aあ中");
        assert_eq!(preedit.selected, 2..2);
        assert!(preedit.mark(None, "", None));
        assert!(!preedit.clear());
    }

    #[test]
    fn invalid_or_oversized_preedit_is_not_shown_or_retained() {
        let mut preedit = Preedit::default();
        assert!(preedit.mark(None, "🫧", Some(1..1)));
        assert_eq!(preedit.selected, 2..2);
        assert!(preedit.mark(Some(1..2), "x", None));
        assert!(preedit.text.is_empty());
        assert!(!preedit.mark(None, "x\u{001b}x", None));
        assert!(!preedit.mark(None, &"x".repeat(LOCAL_LIMIT + 1), None));
        assert!(preedit.text.is_empty());
    }

    #[test]
    fn same_window_repaint_keeps_a_lease_but_switch_and_blur_retire_it() {
        let mut slot = Ownership::default();
        let a = slot.claim(1);
        slot.preedit.mark(None, "first", None);
        assert!(Rc::ptr_eq(&a, &slot.claim(1)));
        assert_eq!(slot.preedit.text, "first");
        let b = slot.claim(2);
        assert!(!slot.owns(1, &a));
        assert!(slot.owns(2, &b));
        assert!(slot.preedit.text.is_empty());
        slot.preedit.mark(None, "second", None);
        assert!(!slot.retire(1));
        assert_eq!(slot.preedit.text, "second");
        assert!(slot.retire(2));
        let again = slot.claim(2);
        assert!(!slot.owns(2, &b));
        assert!(slot.owns(2, &again));
    }

    #[test]
    fn only_nonempty_valid_commits_emit_and_equal_commits_are_independent() {
        let mut preedit = Preedit::default();
        assert!(preedit.mark(None, "拟", None));
        assert_eq!(preedit.finish(None, ""), (true, false));
        assert!(preedit.mark(None, "中", None));
        assert_eq!(preedit.finish(Some(0..1), "中"), (true, true));
        assert_eq!(preedit.finish(None, "中"), (false, true));
        assert_eq!(preedit.finish(None, "\u{001b}"), (false, false));
        assert!(preedit.mark(None, "🫧", None));
        assert_eq!(preedit.finish(Some(1..2), "partial"), (true, false));
    }

    #[test]
    fn commits_use_session_codec_and_original_wire_limit() {
        assert_eq!(
            text_bytes("中", TerminalEncoding::Utf8).unwrap(),
            Ok(b"\xe4\xb8\xad".to_vec())
        );
        assert_eq!(
            text_bytes("中", TerminalEncoding::Gbk).unwrap(),
            Ok(b"\xd6\xd0".to_vec())
        );
        assert!(text_bytes("😀", TerminalEncoding::Gbk).unwrap().is_err());
        assert_eq!(text_bytes("", TerminalEncoding::Utf8), None);
        assert_eq!(text_bytes("\r\u{001b}", TerminalEncoding::Utf8), None);
        assert!(
            text_bytes(&"中".repeat(WIRE_LIMIT / 2), TerminalEncoding::Gbk)
                .unwrap()
                .is_ok()
        );
        assert!(
            text_bytes(&"中".repeat(WIRE_LIMIT / 2 + 1), TerminalEncoding::Gbk)
                .unwrap()
                .is_err()
        );
    }
}
