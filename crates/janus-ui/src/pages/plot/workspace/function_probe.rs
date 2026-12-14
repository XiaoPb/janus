//! Debug-only diagnostic entry points. Synthetic rows never enter the live service.
use super::*;
use janus_services::{GhFrame, ProtocolDescriptor, ProtocolRecord, SessionKey, TransportType};
use std::sync::Arc;

fn fixture(function_id: u8, n: usize, ordinal: u64) -> (GhGroup, GhBatch) {
    let mut fields: Vec<_> = (0..n).map(|i| format!("f{function_id}.raw[{i}]")).collect();
    if n == 13 {
        for (i, key) in [
            "gs[x]", "gs[y]", "gs[z]", "gyro[x]", "temp[0]", "cap[0]", "algo[0]",
        ]
        .iter()
        .enumerate()
        {
            fields[i + 6] = format!("f{function_id}.{key}");
        }
    }
    let g = GhGroup {
        binding: StreamBinding {
            device_id: 0,
            transport: TransportType::BleNative,
            generation: 1,
            protocol: ProtocolDescriptor {
                id: "gh-uprotocol",
                name: "GH µProtocol",
                version: 1,
                max_frame_bytes: 238,
            },
        },
        session: SessionKey {
            session_id: 0,
            epoch: 1,
        },
        route: "ble/synthetic/notify".into(),
        function_id,
        agc_fields: if n == 13 {
            vec![format!("f{function_id}.agc[0]")]
        } else {
            vec![]
        },
        name: match function_id {
            2 => Some("HRV"),
            6 => Some("SPO2"),
            7 => Some("ECG"),
            _ => None,
        },
        revision: 1,
        channel_mask: (1 << n) - 1,
        fields,
        cursor: ordinal,
    };
    let row = ProtocolRecord {
        seq: ordinal,
        metadata: g
            .agc_fields
            .iter()
            .map(|k| (k.clone(), (ordinal % 64) as f64))
            .collect(),
        time_ms: 0,
        route: g.route.clone(),
        text: vec![],
        fields: g
            .fields
            .iter()
            .enumerate()
            .map(|(i, k)| {
                (
                    k.clone(),
                    (ordinal as f64 * 0.1 + i as f64).sin() * (i + 1) as f64,
                )
            })
            .collect(),
        gh: Some(GhFrame {
            function_id,
            frame_id: ordinal as u8,
            ordinal,
            channel_mask: g.channel_mask,
            revision: 1,
            discontinuity: false,
            slot_cfg: None,
            flags: [0; 5],
        }),
    };
    (
        g,
        GhBatch {
            cursor: ordinal,
            dropped: 0,
            records: vec![Arc::new(row)],
        },
    )
}

#[cfg(debug_assertions)]
impl FunctionTab {
    fn probe_chart(&mut self, cols: impl Iterator<Item = usize>) {
        if self.doc.begin_chart() {
            self.doc.draft.as_mut().unwrap().lines = Chart::new(&self.doc.data, cols).lines;
            assert!(self.doc.commit_chart());
        }
    }
    /// Count plotted numeric points in a single frame-aligned document.
    /// Compare each channel to itself, never to a neighbouring channel.
    fn evidence(&mut self, finish: bool, number: usize) {
        let d = &self.doc.data;
        let signals = d
            .names
            .iter()
            .zip(&d.values)
            .filter(|(k, _)| self.group.fields.contains(k))
            .map(|(_, v)| v);
        let points = signals
            .clone()
            .map(|v| v.iter().flatten().count() as u64)
            .sum::<u64>();
        if points == 0 {
            return;
        }
        let (start, before) = *self
            .first
            .get_or_insert_with(|| (std::time::Instant::now(), points));
        if !finish {
            return;
        }
        let different = signals.into_iter().any(|series| {
            let mut values = series.iter().flatten();
            values.next().is_some_and(|v| values.any(|x| x != v))
        });
        let elapsed = start.elapsed().as_millis();
        eprintln!(
            "JANUS_GH_PLOT group={} channels={} before={} after={} interval_ms={} growing={} changed={}",
            number,
            self.group.fields.len(),
            before,
            points,
            elapsed,
            elapsed > 0 && points > before,
            different
        );
    }
}

#[cfg(debug_assertions)]
impl JanusApp {
    pub(crate) fn check_function_plot(&mut self, id: u64, finish: bool) {
        let Ok(b) = self.service.stream_binding(id) else {
            return;
        };
        self.open_functions(b, None);
        self.sync_function_tabs();
        for f in self.plot_workspace.functions.values_mut() {
            if f.doc.charts.is_empty() {
                f.probe_chart(0..f.group.fields.len().min(4));
            }
        }
        self.plot_workspace.evidence(finish);
    }
    pub(crate) fn synthetic_functions(&mut self, ordinal: u64, end: u64) {
        let w = &mut self.plot_workspace;
        for (function, n) in [(2, 13), (6, 4), (7, 2)] {
            let (g, batch) = fixture(function, n, ordinal);
            if let Some(id) = w.function_id(&g) {
                w.functions
                    .get_mut(&id)
                    .unwrap()
                    .update(g, batch, w.defaults);
            } else {
                w.add_function(g, batch).unwrap();
            }
        }
        if ordinal == end / 3 {
            for f in w.functions.values_mut() {
                if f.doc.charts.is_empty() && f.doc.draft.is_none() {
                    if f.group.function_id == 2 {
                        f.probe_chart([0, 1, 2].into_iter());
                        f.probe_chart([6, 7, 8, 13].into_iter());
                    } else {
                        f.probe_chart(0..f.group.fields.len().min(4));
                    }
                }
            }
        }
        if ordinal == 1 || ordinal == end * 2 / 3 {
            let id = *w.functions.keys().nth(usize::from(ordinal > 1)).unwrap();
            w.select_tab(id);
        }
        if ordinal == end {
            let id = *w.functions.keys().next().unwrap();
            w.select_tab(id);
            let d = w.current().unwrap();
            let preserved = d.charts.len() == 2
                && d.charts[0].lines.len() == 3
                && d.charts[1].lines.len() == 4
                && d.data.names[d.charts[1].lines[3].col] == GH_FRAME_ID;
            eprintln!(
                "JANUS_GH_PLOT reselect_preserved={preserved} frames={}",
                d.data.x.len()
            );
        }
        w.evidence(ordinal == end);
        self.route = crate::Route::Plot;
    }
}
#[cfg(debug_assertions)]
impl PlotWorkspace {
    fn evidence(&mut self, finish: bool) {
        if finish {
            eprintln!("JANUS_GH_PLOT functions={}", self.functions.len());
        }
        for (i, f) in self.functions.values_mut().enumerate() {
            f.evidence(finish, i + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn defaults() -> Defaults {
        Defaults {
            skip: 0,
            header: true,
            stats: true,
            linked: false,
            window: 10,
        }
    }
    #[test]
    fn interleaved_functions_share_neither_channels_nor_session_identity() {
        let (g, b) = fixture(2, 9, 1);
        let mut tab = FunctionTab::create(g.clone(), b, defaults()).unwrap();
        let (other, b) = fixture(6, 3, 2);
        tab.update(other, b, defaults());
        assert_eq!(tab.doc.data.x, [1]);
        assert_eq!(tab.doc.data.names.len(), 10);
        assert_eq!(
            tab.doc.data.names.last().unwrap(),
            janus_services::GH_FRAME_ID
        );
        assert!(tab.doc.charts.is_empty());
        assert!(tab.doc.charts.iter().all(|c| c.lines.len() <= 4));
        let mut foreign = g.clone();
        foreign.session.epoch += 1;
        assert!(!same(&foreign, &g));
        foreign = g.clone();
        foreign.route.push('2');
        assert!(!same(&foreign, &g));
        foreign = g.clone();
        foreign.binding.generation += 1;
        assert!(!same(&foreign, &g));
        for i in 2..=12 {
            let (g, b) = fixture(2, 9, i);
            tab.update(g, b, defaults());
        }
        assert_eq!(tab.doc.data.x, (1..=12).collect::<Vec<_>>());
        for v in &tab.doc.data.values {
            assert_eq!(v.len(), 12);
            assert_ne!(v[0], v[11]);
        }
        assert!(tab.doc.begin_chart());
        tab.doc.draft.as_mut().unwrap().lines = Chart::new(&tab.doc.data, 8..9).lines;
        assert!(tab.doc.commit_chart());
    }
    #[test]
    fn frame_column_wraps_without_changing_decoded_order_or_timing() {
        let (g, b) = fixture(2, 2, 255);
        let mut tab = FunctionTab::create(g, b, defaults()).unwrap();
        let (g, b) = fixture(2, 2, 256);
        tab.update(g, b, defaults());
        assert_eq!(tab.doc.data.x, [255, 256]);
        assert_eq!(tab.doc.data.values[2], [Some(255.), Some(0.)]);
        assert_eq!(tab.doc.data.axis.display(26), "26 · ≈1.000 s");
        assert_eq!(tick_label(&tab.doc.data.axis, 256), "256");
        assert_eq!(tab.doc.data.axis.offset("1").unwrap(), 1);
        tab.set_fps("50");
        assert_eq!(tab.doc.data.axis.display(26), "26 · ≈0.500 s");
        for bad in ["", "0", "-1", "nan", "inf", "invalid"] {
            tab.set_fps(bad);
            assert_eq!(tab.doc.data.axis.display(26), "26 · ≈1.000 s");
        }
        assert_eq!(trace_label(&tab.doc, 0, 16), "RAW0");
        tab.doc.linked = true;
        assert!(tab.doc.begin_chart());
        tab.doc.draft.as_mut().unwrap().lines =
            Chart::new(&tab.doc.data, [0, 1, 2].into_iter()).lines;
        assert!(tab.doc.commit_chart());
        assert_eq!(tab.doc.charts[0].lines.len(), 3);
        assert_eq!(
            measurement(
                &tab.doc,
                &tab.doc.charts[0],
                &tab.doc.charts[0].lines[0],
                (255, 257)
            )
            .split_whitespace()
            .count(),
            2
        );
    }
    #[test]
    fn gap_and_sparse_signal_stay_missing_and_format_switch_resets_history() {
        let (g, b) = fixture(2, 3, 1);
        let mut tab = FunctionTab::create(g, b, defaults()).unwrap();
        let (g, mut b) = fixture(2, 3, 2);
        let r = Arc::make_mut(&mut b.records[0]);
        r.gh.as_mut().unwrap().discontinuity = true;
        r.fields.remove(0);
        tab.update(g, b, defaults());
        assert_eq!(tab.doc.data.values[0][1], None);
        assert!(tab.doc.data.window(1, (1, 3), 0).points[1].2);
        let (mut g, mut b) = fixture(2, 4, 1);
        g.revision += 1;
        Arc::make_mut(&mut b.records[0])
            .gh
            .as_mut()
            .unwrap()
            .revision = g.revision;
        tab.update(g, b, defaults());
        assert_eq!(tab.doc.data.x, [1]);
        assert_eq!(tab.doc.data.names.len(), 5);
    }
    #[test]
    fn pause_advance_resume_and_disconnect_are_per_function() {
        let (g, b) = fixture(2, 2, 1);
        let mut tab = FunctionTab::create(g, b, defaults()).unwrap();
        tab.doc.toggle_live_pause();
        for i in 2..2200 {
            let (g, b) = fixture(2, 2, i);
            tab.update(g, b, defaults());
        }
        assert_eq!(tab.doc.data.x, [1]);
        tab.doc.toggle_live_pause();
        assert!(tab.doc.data.x.len() <= MAX_SAMPLES);
        assert_eq!(tab.doc.data.x.last(), Some(&2199));
        tab.freeze();
        let (g, b) = fixture(2, 2, 2200);
        tab.update(g, b, defaults());
        assert_eq!(tab.doc.data.x.last(), Some(&2199));
    }
}
