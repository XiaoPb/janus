//! Logical field references only. Never serialize a device, lease, revision or sample.
use super::*;
use serde::{Deserialize, Serialize};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    rc::Rc,
};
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
    Gatt { service: u16, characteristic: u16 },
}
impl From<Group> for Stream {
    fn from(g: Group) -> Self {
        match g {
            Group::Generic => Self::Generic,
            Group::Rpc(id) => Self::Rpc(id),
            Group::Gh { function, .. } => Self::Gh(function),
            Group::Gatt {
                service,
                characteristic,
            } => Self::Gatt {
                service,
                characteristic,
            },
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
    if cards.is_empty() {
        return Err(());
    }
    encode_layout(protocol, cards)
}
fn encode_layout(protocol: &str, cards: &[Card]) -> Result<Vec<u8>, ()> {
    if cards.len() > LIMIT || cards.iter().any(|c| c.kind.independent()) {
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
fn parse_layout(protocol: &str, bytes: &[u8]) -> Result<Template, ()> {
    if bytes.len() > MAX_BYTES {
        return Err(());
    }
    let template: Template = serde_json::from_slice(bytes).map_err(|_| ())?;
    if template.version != 1 || template.protocol != protocol || template.cards.len() > LIMIT {
        return Err(());
    }
    for widget in &template.cards {
        if widget.kind.independent() || !SPANS.contains(&widget.span) {
            return Err(());
        }
        let mut card = Card {
            group: Group::Generic,
            source: widget.source.clone(),
            kind: Kind::Latest,
            span: widget.span,
        };
        if !(0..Kind::COUNT).any(|_| {
            let allowed = card.kind == widget.kind;
            card.kind = card.next();
            allowed
        }) {
            return Err(());
        }
    }
    Ok(template)
}
#[test]
fn legacy_board_rejects_independent_xy_widget() {
    let card = Card {
        group: Group::Generic,
        source: Source::Signal("CH1".into()),
        kind: Kind::Xy,
        span: 12,
    };
    assert!(encode_layout("justfloat", &[card]).is_err());
    let bytes = br#"{"version":1,"protocol":"justfloat","cards":[{"stream":"generic","source":{"signal":"CH1"},"kind":"xy","span":12}]}"#;
    assert!(parse_layout("justfloat", bytes).is_err());
}
#[test]
fn legacy_board_rejects_independent_spectrum_widget() {
    let card = Card {
        group: Group::Generic,
        source: Source::Signal("CH1".into()),
        kind: Kind::Spectrum,
        span: 12,
    };
    assert!(encode_layout("justfloat", &[card]).is_err());
    let bytes=br#"{"version":1,"protocol":"justfloat","cards":[{"stream":"generic","source":{"signal":"CH1"},"kind":"spectrum","span":12}]}"#;
    assert!(parse_layout("justfloat", bytes).is_err());
}
#[test]
fn legacy_board_rejects_new_independent_widgets() {
    for kind in [
        Kind::Bar,
        Kind::FixedGauge,
        Kind::LedPanel,
        Kind::Histogram,
        Kind::Waterfall,
        Kind::Radar,
        Kind::Sparkline,
        Kind::Terminal,
        Kind::GpsTrack,
        Kind::Trajectory3d,
    ] {
        let card = Card {
            group: Group::Generic,
            source: Source::Signal("CH1".into()),
            kind,
            span: 12,
        };
        assert!(encode_layout("justfloat", &[card]).is_err());
    }
}
fn decode(protocol: &str, choices: &[Card], bytes: &[u8]) -> Result<Vec<Card>, ()> {
    let cards = decode_layout(protocol, choices, bytes)?;
    if cards.is_empty() {
        return Err(());
    }
    Ok(cards)
}

/// The independent workspace resolves revisions only after explicit binding.
pub(crate) fn legacy(bytes: &[u8]) -> Result<(String, Vec<Card>), ()> {
    if bytes.len() > MAX_BYTES {
        return Err(());
    }
    let original: Template = serde_json::from_slice(bytes).map_err(|_| ())?;
    let layout = parse_layout(&original.protocol, bytes)?;
    let cards = layout
        .cards
        .into_iter()
        .map(|w| Card {
            group: match w.stream {
                Stream::Generic => Group::Generic,
                Stream::Rpc(id) => Group::Rpc(id),
                Stream::Gh(function) => Group::Gh {
                    function,
                    revision: 0,
                },
                Stream::Gatt {
                    service,
                    characteristic,
                } => Group::Gatt {
                    service,
                    characteristic,
                },
            },
            source: w.source,
            kind: w.kind,
            span: w.span,
        })
        .collect();
    Ok((layout.protocol, cards))
}
fn decode_layout(protocol: &str, choices: &[Card], bytes: &[u8]) -> Result<Vec<Card>, ()> {
    parse_layout(protocol, bytes)?
        .cards
        .into_iter()
        .map(|widget| {
            if widget.kind.independent() || !SPANS.contains(&widget.span) {
                return Err(());
            }
            let mut card = choices
                .iter()
                .find(|c| Stream::from(c.group) == widget.stream && c.source == widget.source)
                .ok_or(())?
                .clone();
            card.span = widget.span;
            card.kind = Kind::Latest;
            for _ in 0..Kind::COUNT {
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

// One logical template per protocol, not a session or a device. An older open
// board may not clobber a newer explicitly edited layout in another tab.
pub(super) struct Persistence {
    path: PathBuf,
    protocol: &'static str,
    previous: Option<Vec<u8>>,
    restore: bool,
}

impl Persistence {
    pub(super) fn open(root: &Path, protocol: &'static str) -> Result<Self, ()> {
        if !local_path(root)
            || protocol.is_empty()
            || protocol.len() > 64
            || !protocol
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return Err(());
        }
        let path = root.join(format!("dashboard-layout-v1-{protocol}.json"));
        let previous = Self::read_existing(&path, protocol)?;
        let restore = previous.is_some();
        Ok(Self {
            path,
            protocol,
            previous,
            restore,
        })
    }
    fn read_existing(path: &Path, protocol: &str) -> Result<Option<Vec<u8>>, ()> {
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
                let data = read(path)?;
                parse_layout(protocol, &data)?;
                Ok(Some(data))
            }
            Ok(_) => Err(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(()),
        }
    }
    pub(super) fn pending(&self) -> bool {
        self.restore
    }
    pub(super) fn restore(&mut self, choices: &[Card]) -> Option<Vec<Card>> {
        if !self.restore {
            return None;
        }
        let cards = decode_layout(self.protocol, choices, self.previous.as_deref()?).ok()?;
        self.restore = false;
        Some(cards)
    }
    pub(super) fn save(&mut self, cards: &[Card]) -> Result<(), ()> {
        self.restore = false;
        let data = encode_layout(self.protocol, cards)?;
        let parent = self.path.parent().ok_or(())?;
        std::fs::create_dir_all(parent).map_err(|_| ())?;
        let parent = parent.canonicalize().map_err(|_| ())?;
        if !local_path(&parent) {
            return Err(());
        }
        let path = parent.join(self.path.file_name().ok_or(())?);
        // Serialize compare-and-replace across cooperating instances without
        // blocking the UI or retrying another owner's edit after contention.
        let lock_path = path.with_extension("lock");
        if std::fs::symlink_metadata(&lock_path)
            .is_ok_and(|m| !m.is_file() || m.file_type().is_symlink())
        {
            return Err(());
        }
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)
            .map_err(|_| ())?;
        lock.try_lock().map_err(|_| ())?;
        let current = Self::read_existing(&path, self.protocol)?;
        if current != self.previous {
            return Err(());
        }
        if current.as_deref() == Some(data.as_slice()) {
            return Ok(());
        }
        let mut temp = tempfile::NamedTempFile::new_in(&parent).map_err(|_| ())?;
        temp.write_all(&data).map_err(|_| ())?;
        temp.as_file().sync_all().map_err(|_| ())?;
        // Recheck immediately prior to replacing; stale boards cannot overwrite.
        if Self::read_existing(&path, self.protocol)? != self.previous {
            return Err(());
        }
        if current.is_none() {
            temp.persist_noclobber(&path).map_err(|_| ())?;
        } else {
            temp.persist(&path).map_err(|_| ())?;
        }
        self.previous = Some(data);
        Ok(())
    }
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
                            b.edit(Edit::Replace(cards));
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
    fn stats_template_roundtrips_and_text_or_agc_reject_numeric_stats() {
        let protocol = "gh-uprotocol";
        let mut stats = field(1);
        stats.kind = Kind::Stats;
        let encoded = encode(protocol, &[stats]).unwrap();
        let mut restored = field(9);
        restored.kind = Kind::Stats;
        assert_eq!(decode(protocol, &[field(9)], &encoded).unwrap(), [restored]);
        for source in [Source::Text("state".into()), Source::Agc(0)] {
            let mut invalid = field(1);
            invalid.source = source;
            invalid.kind = Kind::Stats;
            let encoded = encode(protocol, &[invalid.clone()]).unwrap();
            assert!(decode(protocol, &[invalid], &encoded).is_err());
        }
    }

    #[test]
    fn heatmap_template_requires_indexed_numeric_channels() {
        let protocol = "gh-uprotocol";
        let mut card = field(1);
        card.kind = Kind::Gauge;
        assert_eq!(card.next(), Kind::Heatmap);
        card.kind = card.next();
        assert_eq!(card.next(), Kind::Latest);
        let encoded = encode(protocol, &[card]).unwrap();
        let mut restored = field(9);
        restored.kind = Kind::Heatmap;
        assert_eq!(decode(protocol, &[field(9)], &encoded).unwrap(), [restored]);
        for source in [
            Source::Text("raw[0]".into()),
            Source::Signal("x".into()),
            Source::Signal("raw[32]".into()),
            Source::Agc(0),
        ] {
            let mut invalid = field(1);
            invalid.source = source;
            invalid.kind = Kind::Heatmap;
            assert!(parse_layout(protocol, &encode(protocol, &[invalid]).unwrap()).is_err());
        }
    }

    #[test]
    fn gauge_template_cycles_roundtrips_and_rejects_non_numeric_fields() {
        let protocol = "gh-uprotocol";
        let mut card = field(1);
        card.kind = Kind::Stats;
        assert_eq!(card.next(), Kind::Gauge);
        card.kind = card.next();
        assert_eq!(card.next(), Kind::Heatmap);
        let encoded = encode(protocol, &[card]).unwrap();
        let mut restored = field(9);
        restored.kind = Kind::Gauge;
        assert_eq!(decode(protocol, &[field(9)], &encoded).unwrap(), [restored]);
        for source in [Source::Text("state".into()), Source::Agc(0)] {
            let mut invalid = field(1);
            invalid.source = source;
            invalid.kind = Kind::Gauge;
            let encoded = encode(protocol, &[invalid.clone()]).unwrap();
            assert!(parse_layout(protocol, &encoded).is_err());
            assert!(decode(protocol, &[invalid], &encoded).is_err());
        }
    }

    #[test]
    fn persisted_layout_restores_only_complete_matches_and_current_revision() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        assert!(!first.pending());
        let mut frame = field(1);
        frame.source = Source::Frame;
        first.save(&[field(1), frame.clone()]).unwrap();
        let mut second = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        let mut frame = frame;
        frame.group = field(9).group;
        assert!(second.restore(&[field(9)]).is_none());
        assert!(second.pending());
        assert_eq!(
            second.restore(&[field(9), frame.clone()]),
            Some(vec![field(9), frame])
        );
        assert!(!second.pending());
        assert!(second.restore(&[field(9)]).is_none());
        assert!(!Persistence::open(dir.path(), "gh-rpc").unwrap().pending());
        second.save(&[]).unwrap();
        let mut restart = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        assert_eq!(restart.restore(&[]), Some(vec![]));
        assert!(!restart.pending());
    }

    #[test]
    fn stale_open_board_cannot_replace_a_more_recent_layout() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        first.save(&[field(1)]).unwrap();
        let mut stale = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        let mut newer = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        let mut changed = field(3);
        changed.span = 24;
        newer.save(&[changed.clone()]).unwrap();
        assert!(stale.save(&[]).is_err());
        let mut restart = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        assert_eq!(restart.restore(&[field(3)]), Some(vec![changed]));
    }

    #[test]
    fn layout_save_does_not_wait_or_replace_while_another_writer_holds_lock() {
        let dir = tempfile::tempdir().unwrap();
        let mut board = Persistence::open(dir.path(), "gh-rpc").unwrap();
        board.save(&[field(1)]).unwrap();
        let path = dir.path().join("dashboard-layout-v1-gh-rpc.json");
        let previous = std::fs::read(&path).unwrap();
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .open(path.with_extension("lock"))
            .unwrap();
        lock.try_lock().unwrap();
        assert!(board.save(&[]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), previous);
        drop(lock);
        board.save(&[]).unwrap();
        assert_ne!(std::fs::read(&path).unwrap(), previous);
    }

    #[test]
    fn persistence_refuses_malformed_or_foreign_existing_data() {
        let dir = tempfile::tempdir().unwrap();
        assert!(Persistence::open(dir.path(), "../external").is_err());
        let mut fresh = Persistence::open(dir.path(), "gh-uprotocol").unwrap();
        let path = dir.path().join("dashboard-layout-v1-gh-uprotocol.json");
        std::fs::write(&path, b"corrupt").unwrap();
        assert!(Persistence::open(dir.path(), "gh-uprotocol").is_err());
        assert!(fresh.save(&[field(1)]).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"corrupt");
        std::fs::write(&path, encode("gh-rpc", &[field(1)]).unwrap()).unwrap();
        assert!(Persistence::open(dir.path(), "gh-uprotocol").is_err());
    }

    #[test]
    fn board_restart_isolates_same_names_and_keeps_damaged_layout_on_edit() {
        let dir = tempfile::tempdir().unwrap();
        let mut first = Board::default();
        first.open_persistence(Some(dir.path()), "gh-rpc");
        let mut selected = field(1);
        selected.group = Group::Rpc(Some(1));
        first.edit(Edit::Add(selected.clone()));
        assert!(!first.persistence_error);
        let path = first.persistence.as_ref().unwrap().path.clone();
        drop(first);

        let mut other = selected.clone();
        other.group = Group::Rpc(Some(2));
        let mut restarted = Board::default();
        restarted.open_persistence(Some(dir.path()), "gh-rpc");
        restarted.choices = vec![other.clone(), selected.clone()];
        restarted.restore();
        assert_eq!(restarted.layout.cards, [selected]);
        drop(restarted);

        let mut damaged = std::fs::read(&path).unwrap();
        damaged.truncate(damaged.len() / 2);
        std::fs::write(&path, &damaged).unwrap();
        let mut fallback = Board::default();
        fallback.open_persistence(Some(dir.path()), "gh-rpc");
        fallback.choices = vec![other.clone()];
        fallback.restore();
        assert!(fallback.persistence_error);
        assert!(fallback.layout.cards.is_empty());
        fallback.edit(Edit::Add(other.clone()));
        assert_eq!(fallback.layout.cards, [other]);
        assert_eq!(std::fs::read(path).unwrap(), damaged);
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

#[test]
fn gatt_legacy_template_retains_exact_service_characteristic() {
    let mut card = Card {
        group: Group::Gatt {
            service: 0x180d,
            characteristic: 0x2a37,
        },
        source: Source::Signal("gatt.180d.2a37.heart_rate_bpm".into()),
        kind: Kind::Latest,
        span: 8,
    };
    let bytes = encode("ble-gatt", &[card.clone()]).unwrap();
    assert_eq!(
        legacy(&bytes).unwrap(),
        ("ble-gatt".into(), vec![card.clone()])
    );
    assert_eq!(
        decode("ble-gatt", &[card.clone()], &bytes).unwrap(),
        vec![card.clone()]
    );
    card.group = Group::Gatt {
        service: 0x180f,
        characteristic: 0x2a37,
    };
    assert!(decode("ble-gatt", &[card], &bytes).is_err());
}
