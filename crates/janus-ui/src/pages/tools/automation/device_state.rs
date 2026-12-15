use super::*;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Address {
    pub key: Option<SessionKey>,
    pub section: usize,
}

pub(super) struct DraftShelf<T>(std::collections::HashMap<Address, T>);
impl<T> Default for DraftShelf<T> {
    fn default() -> Self {
        Self(Default::default())
    }
}
impl<T> DraftShelf<T> {
    pub fn park(&mut self, address: Address, value: T) {
        self.0.insert(address, value);
    }
    pub fn take(&mut self, address: Address) -> Option<T> {
        self.0.remove(&address)
    }
    pub fn get(&self, address: Address) -> Option<&T> {
        self.0.get(&address)
    }
    pub fn find_mut(&mut self, mut pred: impl FnMut(&T) -> bool) -> Option<&mut T> {
        self.0.values_mut().find(|entry| pred(entry))
    }
    pub fn any(&self, predicate: impl FnMut(&T) -> bool) -> bool {
        self.0.values().any(predicate)
    }
}
static NEXT_EDITOR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
pub struct Draft {
    pub owner: u64,
    pub body: Entity<gpui_kit::base::input::TextareaState>,
    pub rx: Option<Wire>,
    pub f: [Entity<InputState>; 12],
    pub choice: [usize; 5],
    pub immediate: bool,
    pub dirty: bool,
    pub import: Option<(Library, usize)>,
    pub local_files: [Option<(WorkspaceFile, Library)>; 3],
    pub draft_catalog: Option<WorkspaceFile>,
    pub sequence_catalog: Option<WorkspaceFile>,
    pub local_payload: bool,
    pub local_steps: bool,
    pub picked: Option<(usize, String)>,
    pub payload_source: Option<(usize, String)>,
    pub sequence_sources: Vec<(usize, String)>,
    pub steps: Vec<Step>,
    pub selected: Option<usize>,
    pub notice: Option<(&'static str, &'static str)>,
    pub preview: Option<String>,
    pub(super) lua: lua::Editor,
}
impl Draft {
    pub(super) fn new(w: &mut Window, cx: &mut Ctx<'_>) -> Self {
        let owner = NEXT_EDITOR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let defaults = ["", "1000", "0", "", "", "", "", "1000", "0", "0", "", ""];
        let f = std::array::from_fn(|i| {
            let e = cx.new(|cx| InputState::new(w, cx).default_value(defaults[i]));
            cx.subscribe_in(&e, w, move |app, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    if i != QUERY
                        && let Some(editor) = app.toolbox.editor_for_mut(owner)
                    {
                        editor.dirty = true;
                        editor.preview = None;
                        editor.notice = None;
                    }
                    cx.notify();
                }
            })
            .detach();
            e
        });
        let body = cx.new(|cx| {
            gpui_kit::base::input::TextareaState::new(w, cx)
                .auto_grow(2, 6)
                .soft_wrap(true)
                .submit_on_enter(false)
        });
        cx.subscribe_in(&body, w, move |app, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                if let Some(editor) = app.toolbox.editor_for_mut(owner) {
                    editor.dirty = true;
                    editor.preview = None;
                    editor.notice = None;
                }
                cx.notify();
            }
        })
        .detach();
        Self {
            owner,
            body,
            rx: None,
            f,
            choice: [0; 5],
            immediate: false,
            dirty: false,
            import: None,
            local_files: [None, None, None],
            draft_catalog: None,
            sequence_catalog: None,
            local_payload: false,
            local_steps: false,
            picked: None,
            payload_source: None,
            sequence_sources: vec![],
            steps: vec![],
            selected: None,
            notice: None,
            preview: None,
            lua: lua::Editor::new(w, cx, owner),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::{Address, DraftShelf, SessionKey};
    #[test]
    fn device_mode_and_epoch_keep_independent_drafts() {
        let a = Address {
            key: Some(SessionKey {
                session_id: 9,
                epoch: 1,
            }),
            section: 0,
        };
        let b = Address {
            key: Some(SessionKey {
                session_id: 10,
                epoch: 1,
            }),
            section: 0,
        };
        let replies = Address { section: 2, ..a };
        let mut shelf = DraftShelf::default();
        shelf.park(a, "COM9 timer");
        shelf.park(b, "COM10 timer");
        shelf.park(replies, "COM9 replies");
        assert_eq!(shelf.take(a), Some("COM9 timer"));
        assert_eq!(shelf.take(b), Some("COM10 timer"));
        assert_eq!(shelf.take(replies), Some("COM9 replies"));
        let mut key = a.key.unwrap();
        key.epoch += 1;
        assert_eq!(
            shelf.take(Address {
                key: Some(key),
                ..a
            }),
            None
        );
    }
}
