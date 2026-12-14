//! Debug-only diagnostic entry points. Synthetic rows never enter the live service.
use super::*;
use janus_services::{GhFrame, ProtocolDescriptor, ProtocolRecord, SessionKey, TransportType};
use std::sync::Arc;

fn fixture(function_id: u8, n: usize, ordinal: u64) -> (GhGroup, GhBatch) {
    let fields: Vec<_> = (0..n).map(|i| format!("f{function_id}.raw[{i}]")).collect();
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
        metadata: Default::default(),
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
    /// Count plotted numeric points in a single frame-aligned document.
    /// Compare each channel to itself, never to a neighbouring channel.
    fn evidence(&mut self, finish: bool, number: usize) {
        let d = &self.doc.data;
        let points = d
            .values
            .iter()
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
        let different = d.values.iter().any(|series| {
            let mut values = series.iter().flatten();
            values.next().is_some_and(|v| values.any(|x| x != v))
        });
        let elapsed = start.elapsed().as_millis();
        eprintln!(
            "JANUS_GH_PLOT group={} channels={} before={} after={} interval_ms={} growing={} changed={}",
            number,
            d.names.len(),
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
        self.plot_workspace.evidence(finish);
    }
    pub(crate) fn synthetic_functions(&mut self, ordinal: u64, end: u64) {
        let w = &mut self.plot_workspace;
        for (function, n) in [(2, 6), (6, 3), (7, 2)] {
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
        if ordinal == 1 || ordinal == end / 2 {
            let id = *w.functions.keys().nth(usize::from(ordinal > 1)).unwrap();
            w.select_tab(id);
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
        assert_eq!(tab.doc.data.names.len(), 9);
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
        assert_eq!(tab.doc.data.names.len(), 4);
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
