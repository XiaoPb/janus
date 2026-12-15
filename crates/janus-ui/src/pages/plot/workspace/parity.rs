//! Deterministic inputs for a dedicated --parity=<id> mock process.
//! No screenshot pixels, file IO, or routes approximated by unrelated states.
use super::*;

const SCENES: &[&str] = &[
    "plot-empty",
    "plot-import",
    "plot-time-seconds",
    "plot-metadata",
    "plot-error",
    "plot-na-recovery",
    "plot-index",
    "plot-nohead",
    "plot-source",
    "plot-unbound",
    "plot-ready",
    "plot-failure",
    "plot-stream",
    "plot-paused",
    "plot",
    "plot-channel-dropdown",
    "plot-config",
    "plot-config-acc",
    "plot-limit",
    "plot-more",
    "plot-three",
    "plot-switch",
    "plot-switched",
    "plot-zoom",
    "plot-four",
    "plot-offset",
    "plot-aligned",
    "plot-shared",
    "plot-independent",
    "plot-clean",
    "plot-hover",
    "plot-hide",
    "plot-height",
    "plot-after-remove",
    "plot-y-acc",
    "plot-only-acc",
    "plot-indexed",
];

fn input(id: &str) -> Import {
    let mut file = Import::sample();
    // Reorder complete synthetic columns for the R5 atlas, not imported files.
    file.raw = file
        .raw
        .lines()
        .enumerate()
        .map(|(i, row)| {
            if i < 2 {
                return row.to_owned();
            }
            let mut fields = row.split(',').collect::<Vec<_>>();
            fields[..3].rotate_right(1);
            let row = fields.join(",");
            match (id, i) {
                ("plot-time-seconds", 2) => format!("Time (s),{row}"),
                ("plot-time-seconds", _) => format!("{}.{:02},{row}", (i - 3) / 100, (i - 3) % 100),
                _ => row,
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    match id {
        "plot-na-recovery" => {
            file = Import::picked("Time (s),IR,Red\n0,101,212\n0.01,N/A,211\n0.02,103,210".into());
        }
        "plot-error" => {
            file.raw = file
                .raw
                .lines()
                .enumerate()
                .map(|(i, row)| {
                    if i == 4 {
                        let mut fields: Vec<&str> = row.split(',').collect();
                        fields[1] = "invalid";
                        fields.join(",")
                    } else {
                        row.to_owned()
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
        }
        "plot-metadata" => file.skip = "0".into(),
        "plot-index" | "plot-indexed" => file.rate.clear(),
        "plot-nohead" => {
            file.header = false;
            file.raw = file
                .raw
                .lines()
                .enumerate()
                .filter_map(|(i, row)| (i != 2).then_some(row))
                .collect::<Vec<_>>()
                .join("\n");
        }
        _ => {}
    }
    file
}

fn stage_chart(doc: &mut Document, id: &str) -> bool {
    doc.is_example = true;
    doc.import = Some((2, true));
    doc.original_file = Some(input(id));
    doc.linked = true;
    let [first, second] = doc.charts.as_mut_slice() else {
        return false;
    };
    if first.lines.len() != 4 || second.lines.len() != 3 {
        return false;
    }
    match id {
        "plot" => {}
        "plot-four" => {
            first.assign(3);
            first.assign(3);
            if first.lines.len() != 4 {
                return false;
            }
        }
        "plot-channel-dropdown" => {
            first.channel_draft = Some(first.lines.iter().map(|l| l.col).collect());
        }
        "plot-config" => first.configure = true,
        "plot-config-acc" => second.configure = true,
        "plot-limit" => {
            first.configure = true;
            first.assign(4);
            if first.error.is_none() {
                return false;
            }
        }
        "plot-offset" => first.offsets = true,
        "plot-aligned" => {
            first.offsets = true;
            if first.edit(&doc.data.axis, 1, "8").is_err() {
                return false;
            }
        }
        "plot-shared" => first.shared = true,
        "plot-y-acc" => second.shared = true,
        "plot-switch" | "plot-switched" => {
            first.configure = true;
            if !first.draft_replacement(3, 4, doc.data.names.len()) {
                return false;
            }
            if id == "plot-switched" {
                first.configure = false;
                if !first.apply_replacement(doc.data.names.len()) {
                    return false;
                }
            }
        }
        "plot-zoom" => doc.navigate(0, 100, 300),
        "plot-independent" => {
            doc.linked = false;
            doc.navigate(1, 100, 300);
        }
        "plot-more" => {
            if !doc.begin_chart() {
                return false;
            }
            let Some(draft) = doc.draft.as_mut() else {
                return false;
            };
            draft.assign(0);
            draft.assign(4);
        }
        "plot-three" => {
            doc.show_stats = false;
            doc.charts
                .push(Chart::new(&doc.data, [0, 4].into_iter()).numbered(3));
        }
        "plot-hide" => first.lines[3].visible = false,
        "plot-hover" => first.cursor = Some(324),
        "plot-clean" => doc.show_stats = false,
        "plot-height" => first.height = 285.,
        "plot-after-remove" => {
            doc.charts.remove(1);
            doc.charts[0].height = 285.;
        }
        "plot-only-acc" => {
            doc.charts.remove(0);
            doc.charts[0].height = 285.;
        }
        "plot-indexed" => {
            if doc.data.axis != Axis::Index {
                return false;
            }
            first.offsets = true;
        }
        _ => return false,
    }
    true
}

impl PlotWorkspace {
    pub fn supports_scene(id: &str) -> bool {
        SCENES.contains(&id)
    }
    pub fn stage_scene(&mut self, id: &str, window: &mut Window, cx: &mut Cx<'_>) -> bool {
        if !Self::supports_scene(id)
            || !std::env::args().any(|arg| arg.strip_prefix("--parity=") == Some(id))
            || std::env::var("JANUS_BACKEND").as_deref() != Ok("mock")
            || !self.csv.documents.is_empty()
            || self.live.is_some()
        {
            return false;
        }
        self.select_tab(0);
        self.invalidate();
        match id {
            "plot-empty" => {
                self.pane.entry = SourcePage::Choose;
                true
            }
            "plot-import" | "plot-time-seconds" | "plot-index" | "plot-error" | "plot-metadata"
            | "plot-nohead" | "plot-na-recovery" => {
                let file = input(id);
                let (parsed, suggestion) = parse_preview(&file);
                self.pane.suggested_skip = suggestion;
                if parsed.is_err()
                    != matches!(id, "plot-metadata" | "plot-error" | "plot-na-recovery")
                {
                    return false;
                }
                self.pane.entry = SourcePage::Csv;
                self.pane.title = if id == "plot-index" {
                    "motion.csv"
                } else {
                    "pulse_run.csv"
                }
                .into();
                [
                    self.pane.skip,
                    self.pane.rate,
                    self.pane.time,
                    self.pane.columns,
                ] = Self::options_fields(&file, window, cx);
                self.pane.file = file;
                self.pane
                    .preview
                    .resolve(self.pane.preview.revision, parsed);
                true
            }
            "plot-source" | "plot-unbound" => {
                self.pane.entry = SourcePage::Protocol;
                // Use the real Mock Scope so edits round-trip via the Protocols page.
                self.pane.source_target = 0;
                self.parity_sources = None;
                true
            }
            "plot-ready" | "plot-failure" => {
                self.pane.entry = SourcePage::Protocol;
                let source = Source {
                    endpoint: "uart".into(),
                    route: "serial/rx".into(),
                    revision: 3,
                    ..Source::demo()
                };
                self.sources = vec![source.clone()];
                self.parity_sources = Some(self.sources.clone());
                if !self.await_first(source.clone()) {
                    return false;
                }
                if id == "plot-failure" {
                    return self.mock_incomplete(&source, self.clock);
                }
                self.first_frame
                    .as_ref()
                    .is_some_and(|p| p.bad_width.is_none())
            }
            "plot-stream" | "plot-paused" => {
                self.sources = vec![Source::demo()];
                self.parity_sources = Some(self.sources.clone());
                self.start_live(Source::demo(), cx);
                let Some(doc) = self.live.as_mut() else {
                    return false;
                };
                for i in 0..180 {
                    doc.receive(&Source::demo(), 0, 25. + (i as f64 * 0.17).sin() * 2.5);
                }
                doc.paused = id == "plot-paused";
                true
            }
            _ => {
                let Ok(data) = input(id).parse() else {
                    return false;
                };
                let name = if id == "plot-indexed" {
                    "motion.csv"
                } else {
                    "pulse_run.csv"
                };
                let Ok(key) = self.csv.insert(name.into(), data) else {
                    return false;
                };
                let Some((_, doc)) = self.csv.documents.get_mut(&key) else {
                    return false;
                };
                if !stage_chart(doc, id) {
                    self.csv.close(key);
                    return false;
                }
                self.select_tab(key);
                true
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_fallback_for_missing_scene() {
        for id in ["plot-unknown", "plot-failure-unavailable", ""] {
            assert!(!PlotWorkspace::supports_scene(id));
        }
        assert_eq!(
            SCENES.len(),
            SCENES
                .iter()
                .collect::<std::collections::HashSet<_>>()
                .len()
        );
    }
    #[test]
    fn recovery_scene_requires_opt_in_and_hard_error_stays_invalid() {
        let mut file = input("plot-na-recovery");
        assert_eq!(file.parse().unwrap_err(), CsvIssue::InvalidNumber(3, 2));
        file.allow_na = true;
        let data = file.parse().unwrap();
        assert_eq!(data.x, [0, 10_000_000, 20_000_000]);
        assert_eq!(data.values[0][1], None);
        assert_eq!(data.values[1][1], Some(211.));
        let mut bad = input("plot-error");
        bad.allow_na = true;
        assert!(bad.parse().is_err());
    }
    #[test]
    fn fixture_uses_real_validation_and_chart_actions() {
        assert_eq!(
            input("plot-error").parse().unwrap_err(),
            CsvIssue::InvalidNumber(5, 2)
        );
        let timed = input("plot-time-seconds").parse().unwrap();
        assert!(matches!(timed.axis, Axis::Time { unix: false, .. }));
        assert_eq!(timed.names.len(), 7);
        assert_eq!(&timed.x[..2], &[0, 10_000_000]);
        assert_eq!(input("plot-index").parse().unwrap().axis, Axis::Index);
        assert!(input("plot-metadata").parse().is_err());
        assert_eq!(input("plot-nohead").parse().unwrap().names[0], "C1");
        for id in &SCENES[SCENES.iter().position(|id| *id == "plot").unwrap()..] {
            let mut doc = Document::build(input(id).parse().unwrap());
            assert!(stage_chart(&mut doc, id), "{id}");
            match *id {
                "plot-channel-dropdown" => {
                    assert_eq!(
                        doc.charts[0].channel_draft.as_deref(),
                        Some([0, 1, 2, 3].as_slice())
                    );
                    assert!(doc.charts[1].channel_draft.is_none());
                    assert!(!doc.charts[0].configure);
                }
                "plot-switch" => {
                    assert_eq!(doc.charts[0].replacement, Some((3, 4)));
                    assert_eq!(&doc.data.names[..4], ["Green", "Red", "IR", "Blue"]);
                    assert_eq!(
                        add_chart::preview(&doc, &doc.charts[0], 3, 4, false),
                        "替换 Blue [ADC]  →  AccX [g] · 右轴 2"
                    );
                    assert_eq!(doc.charts[0].lines[3].col, 3);
                }
                "plot-switched" => {
                    assert_eq!(doc.charts[0].replacement, None);
                    assert_eq!(doc.charts[0].lines[3].col, 4);
                }
                "plot-aligned" => assert_eq!(doc.charts[0].lines[1].delta, 8),
                "plot-zoom" => assert!(doc.charts.iter().all(|c| c.range == (100, 300))),
                "plot-independent" => assert_ne!(doc.charts[0].range, doc.charts[1].range),
                "plot-limit" => assert_eq!(doc.charts[0].lines.len(), 4),
                "plot-more" => {
                    assert_eq!(doc.charts.len(), 2);
                    let draft = doc.draft.as_ref().unwrap();
                    assert_eq!(draft.lines.len(), 2);
                    assert_eq!(draft.lines[0].col, 0);
                    assert_eq!(draft.lines[1].col, 4);
                    doc.running = true;
                    doc.elapsed = 1.25;
                    assert_eq!(doc.reveal_chart.get(), None);
                    assert!(doc.commit_chart());
                    assert_eq!(doc.reveal_chart.take(), Some(2));
                    assert_eq!(doc.reveal_chart.take(), None);
                    assert!(doc.running);
                    assert_eq!(doc.elapsed, 1.25);
                }
                "plot-three" => assert_eq!(doc.charts.len(), 3),
                "plot-indexed" => assert_eq!(doc.data.axis, Axis::Index),
                _ => {}
            }
        }
    }
}
