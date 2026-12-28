//! Logical field references only. Never serialize a device, lease, revision or sample.
use super::*;
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path, rc::Rc};
const MAX_BYTES: usize = 64 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Template {
    version: u8,
    protocol: String,
    cards: Vec<Widget>,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Stream {
    Generic,
    Rpc(Option<u8>),
    Gh(u8),
}
impl From<Group> for Stream {
    fn from(g: Group) -> Self {
        match g {
            Group::Generic => Self::Generic,
            Group::Rpc(id) => Self::Rpc(id),
            Group::Gh { function, .. } => Self::Gh(function),
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Widget {
    stream: Stream,
    source: Source,
    kind: Kind,
    span: usize,
}
fn encode(protocol: &str, cards: &[Card]) -> Result<Vec<u8>, ()> {
    if !(1..=LIMIT).contains(&cards.len()) {
        return Err(());
    }
    let template = Template {
        version: 1,
        protocol: protocol.into(),
        cards: cards
            .iter()
            .map(|c| Widget {
                stream: c.group.into(),
                source: c.source.clone(),
                kind: c.kind,
                span: c.span,
            })
            .collect(),
    };
    let data = serde_json::to_vec_pretty(&template).map_err(|_| ())?;
    if data.len() > MAX_BYTES {
        return Err(());
    }
    Ok(data)
}
fn decode(protocol: &str, choices: &[Card], bytes: &[u8]) -> Result<Vec<Card>, ()> {
    if bytes.len() > MAX_BYTES {
        return Err(());
    }
    let template: Template = serde_json::from_slice(bytes).map_err(|_| ())?;
    if template.version != 1
        || template.protocol != protocol
        || !(1..=LIMIT).contains(&template.cards.len())
    {
        return Err(());
    }
    template
        .cards
        .into_iter()
        .map(|widget| {
            if !SPANS.contains(&widget.span) {
                return Err(());
            }
            let mut card = choices
                .iter()
                .find(|c| Stream::from(c.group) == widget.stream && c.source == widget.source)
                .ok_or(())?
                .clone();
            card.span = widget.span;
            card.kind = Kind::Latest;
            for _ in 0..4 {
                if card.kind == widget.kind {
                    return Ok(card);
                }
                card.kind = card.next()
            }
            Err(())
        })
        .collect()
}
fn read(path: &Path) -> Result<Vec<u8>, ()> {
    if !local_path(path)
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        || !path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|s| !s.contains(':'))
    {
        return Err(());
    }
    let path = path.canonicalize().map_err(|_| ())?;
    if !local_path(&path) || !path.is_file() {
        return Err(());
    }
    let mut bytes = vec![];
    std::fs::File::open(path)
        .map_err(|_| ())?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() > MAX_BYTES {
        return Err(());
    }
    Ok(bytes)
}
pub(super) fn choose(tab: &mut Tab, save: bool, cx: &mut Context<JanusApp>) {
    let id = tab.id;
    let lease = tab.lease.clone();
    let protocol = lease.binding.protocol.id;
    let b = &mut tab.board;
    let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into())) else {
        b.template_error = true;
        return;
    };
    let task = Rc::new(());
    b.pending = Some(task.clone());
    b.template_error = false;
    let save_picker = save.then(|| cx.prompt_for_new_path(&dir, Some("dashboard.json")));
    let open_picker = (!save).then(|| {
        cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        })
    });
    let cards = b.layout.cards.clone();
    cx.spawn(async move |this, cx| {
        let result = if let Some(p) = save_picker {
            match p.await {
                Ok(Ok(Some(path))) => {
                    cx.background_spawn(async move {
                        let bytes = encode(protocol, &cards)?;
                        publish_json(&path, &bytes).map_err(|_| ())?;
                        Ok(None)
                    })
                    .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(()),
            }
        } else if let Some(p) = open_picker {
            match p.await {
                Ok(Ok(Some(mut paths))) if paths.len() == 1 => {
                    cx.background_spawn(async move { read(&paths.remove(0)).map(Some) })
                        .await
                }
                Ok(Ok(None)) => Ok(None),
                _ => Err(()),
            }
        } else {
            Err(())
        };
        let _ = this.update(cx, |app, cx| {
            let valid = lease.valid(app);
            let Some(tab) = app
                .protocol_panel
                .live
                .desk
                .lookup(id)
                .filter(|t| t.lease == lease)
            else {
                return;
            };
            let b = &mut tab.board;
            if !b.pending.as_ref().is_some_and(|p| Rc::ptr_eq(p, &task)) {
                return;
            }
            b.pending = None;
            if valid {
                b.refresh(&app.service);
                b.template_error = match result {
                    Ok(Some(bytes)) => match decode(protocol, &b.choices, &bytes) {
                        Ok(cards) => {
                            b.layout.apply(Edit::Replace(cards));
                            false
                        }
                        Err(()) => true,
                    },
                    Ok(None) => false,
                    Err(()) => true,
                };
            }
            cx.notify()
        });
    })
    .detach();
}
#[cfg(test)]
mod tests {
    use super::*;
    fn field(revision: u64) -> Card {
        Card {
            source: Source::Signal("f0.raw[0]".into()),
            group: Group::Gh {
                function: 0,
                revision,
            },
            kind: Kind::Trend,
            span: 12,
        }
    }
    #[test]
    fn template_file_roundtrip_and_limits() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("看板.json");
        let bytes = encode("gh-uprotocol", &[field(1)]).unwrap();
        publish_json(&file, &bytes).unwrap();
        assert!(publish_json(&file, b"{}").is_err());
        let data = read(&file).unwrap();
        assert_eq!(
            decode("gh-uprotocol", &[field(9)], &data).unwrap(),
            [field(9)]
        );
        assert!(encode("gh-uprotocol", &vec![field(1); LIMIT + 1]).is_err());
        let mut obj: serde_json::Value = serde_json::from_slice(&data).unwrap();
        obj["version"] = 2.into();
        assert!(
            decode(
                "gh-uprotocol",
                &[field(1)],
                &serde_json::to_vec(&obj).unwrap()
            )
            .is_err()
        );
        let huge = dir.path().join("huge.json");
        std::fs::write(&huge, vec![0; MAX_BYTES + 1]).unwrap();
        assert!(read(&huge).is_err());
    }
    #[test]
    fn dragged_width_and_order_roundtrip_on_a_new_revision() {
        let signal = field(2);
        let mut frame = signal.clone();
        frame.source = Source::Frame;
        let mut layout = Layout {
            cards: vec![signal, frame],
            ..Default::default()
        };
        layout.apply(Edit::Move(1, 0));
        layout.apply(Edit::SetSpan(0, 24));
        let data = encode("gh-uprotocol", &layout.cards).unwrap();
        let live = field(8);
        let mut frame = live.clone();
        frame.source = Source::Frame;
        let cards = decode("gh-uprotocol", &[live.clone(), frame.clone()], &data).unwrap();
        frame.span = 24;
        assert_eq!(cards, [frame, live]);
    }
    #[test]
    fn templates_rebind_and_undo_without_serializing_runtime_state() {
        let protocol = "gh-uprotocol";
        let bytes = encode(protocol, &[field(3), field(3)]).unwrap();
        let s = std::str::from_utf8(&bytes).unwrap();
        for k in ["session", "device", "revision", "route", "samples"] {
            assert!(!s.contains(k))
        }
        let choices = [field(7)];
        let cards = decode(protocol, &choices, &bytes).unwrap();
        assert_eq!(cards, [field(7), field(7)]);
        let mut l = Layout::default();
        l.apply(Edit::Add(field(7)));
        l.apply(Edit::Replace(cards));
        l.apply(Edit::Undo);
        assert_eq!(l.cards, [field(7)]);
        assert!(decode("gh-rpc", &choices, &bytes).is_err());
        assert!(decode(protocol, &[], &bytes).is_err());
        assert!(decode(protocol, &choices, &vec![0; MAX_BYTES + 1]).is_err());
        for (k, v) in [
            ("span", serde_json::json!(10)),
            ("kind", serde_json::json!("bits")),
            ("command", serde_json::json!("send")),
        ] {
            let mut obj: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            obj["cards"][1][k] = v;
            assert!(decode(protocol, &choices, &serde_json::to_vec(&obj).unwrap()).is_err());
        }
    }
}
