//! Debug-only diagnostic entry points. Synthetic rows never enter the live service.
use super::*;
use janus_services::{GhFrame, ProtocolDescriptor, ProtocolRecord, SessionKey, TransportType};
use std::sync::Arc;

fn fixture(function_id: u8, n: usize, ordinal: u64) -> (GhGroup, GhBatch) {
    let mut fields: Vec<_> = (0..n).map(|i| format!("f{function_id}.raw[{i}]")).collect();
    if function_id == 6 && n == 12 {
        for (i, key) in [
            "gs[x]", "gs[y]", "gs[z]", "algo[0]", "algo[1]", "algo[2]", "algo[3]", "algo[4]",
        ]
        .iter()
        .enumerate()
        {
            fields[i + 4] = format!("f{function_id}.{key}");
        }
    } else if n == 13 {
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
        rpc: None,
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
    pub(crate) fn check_function_plot(&mut self, id: u64, finish: bool, cx: &mut Cx<'_>) {
        let Ok(b) = self.service.stream_binding(id) else {
            return;
        };
        self.open_functions(b, None, cx);
        self.sync_function_tabs();
        self.plot_workspace.evidence(finish);
    }
    pub(crate) fn synthetic_functions(&mut self, ordinal: u64, end: u64) {
        let w = &mut self.plot_workspace;
        for (function, n) in [(2, 13), (6, 12), (7, 2)] {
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
        if ordinal == 1 || ordinal == end * 2 / 3 {
            let function_id = if ordinal == 1 { 6 } else { 2 };
            let id = *w
                .functions
                .iter()
                .find(|(_, f)| f.group.function_id == function_id)
                .unwrap()
                .0;
            w.select_tab(id);
        }
        if ordinal == end {
            let id = *w
                .functions
                .iter()
                .find(|(_, f)| f.group.function_id == 6)
                .unwrap()
                .0;
            w.select_tab(id);
            let d = w.current().unwrap();
            let sizes = d.charts.iter().map(|c| c.lines.len()).collect::<Vec<_>>();
            assert_eq!(sizes, [4, 3, 4, 1]);
            for (i, trace) in d.charts[2..].iter().flat_map(|c| &c.lines).enumerate() {
                assert_eq!(d.data.names[trace.col], format!("f6.algo[{i}]"));
                assert!(d.data.values[trace.col].iter().flatten().count() > 1);
            }
            eprintln!(
                "JANUS_GH_PLOT defaults=4/3/4/1 function=SPO2 observed_algo=5 frames={}",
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
    fn footer_counts_retained_and_total_frames_across_wrap_and_pause() {
        let (g, mut b) = fixture(6, 3, 257);
        b.dropped = 256;
        let mut tab = FunctionTab::create(g, b, defaults()).unwrap();
        assert!(
            tab.description(false)
                .contains("缓存 1 帧 · 绘图已接收 1 帧 · Frame ID 1")
        );
        tab.doc.paused = true;
        let (g, b) = fixture(6, 3, 258);
        tab.update(g, b, defaults());
        let status = tab.description(true);
        assert!(status.contains("2 cached frames · Plot received 2 frames · Frame ID 1"));
        assert!(!status.contains("dropped"));
        let (g, mut b) = fixture(6, 3, 270);
        b.dropped = 11;
        tab.update(g, b, defaults());
        assert_eq!(tab.cursor, 270);
        assert_eq!(tab.received, 3);
        assert_eq!(tab.doc.queued.as_ref().unwrap().x, [257, 258, 270]);
        tab.freeze();
        assert!(tab.doc.stale && !tab.doc.paused && tab.doc.queued.is_none());
        assert_eq!(tab.doc.data.x, [257, 258, 270]);
        assert!(
            tab.description(true)
                .contains("3 cached frames · Plot received 3 frames")
        );
    }
    #[test]
    fn interleaved_functions_share_neither_channels_nor_session_identity() {
        let (g, b) = fixture(2, 9, 1);
        let mut tab = FunctionTab::create(g.clone(), b, defaults()).unwrap();
        let (other, b) = fixture(6, 3, 2);
        tab.update(other, b, defaults());
        assert_eq!(tab.doc.data.x, [1]);
        assert_eq!(tab.doc.data.names.len(), 19);
        assert!(tab.doc.data.names.iter().any(|name| name == GH_FRAME_ID));
        assert_eq!(
            tab.doc
                .charts
                .iter()
                .map(|c| c.lines.len())
                .collect::<Vec<_>>(),
            [4, 3, 4, 2]
        );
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
        for (name, v) in tab.doc.data.names.iter().zip(&tab.doc.data.values) {
            assert_eq!(v.len(), 12);
            if g.fields.contains(name) || name == GH_FRAME_ID {
                assert_ne!(v[0], v[11]);
            } else {
                assert!(v.iter().all(Option::is_none));
            }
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
        assert_eq!(tab.doc.charts[4].lines.len(), 3);
        assert_eq!(
            measurement(
                &tab.doc,
                &tab.doc.charts[4],
                &tab.doc.charts[4].lines[0],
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
        assert_eq!(tab.doc.data.names.len(), 14);
    }
    #[test]
    fn hrv_presets_keep_four_rri_and_two_quality_metrics_without_losing_a_field() {
        let (mut g, mut b) = fixture(2, 4, 2725);
        let r = Arc::make_mut(&mut b.records[0]);
        for (i, value) in [800., 0., 0., 0., 100., 1.].into_iter().enumerate() {
            let key = format!("f2.algo[{i}]");
            g.fields.push(key.clone());
            r.fields.push((key, value));
        }
        let mut tab = FunctionTab::create(g, b, defaults()).unwrap();
        let d = &mut tab.doc;
        assert_eq!(
            d.charts.iter().map(|c| c.lines.len()).collect::<Vec<_>>(),
            [4, 3, 4, 2]
        );
        let lines: Vec<_> = d.charts[2..].iter().flat_map(|c| &c.lines).collect();
        for (i, (line, value)) in lines
            .into_iter()
            .zip([800., 0., 0., 0., 100., 1.])
            .enumerate()
        {
            assert_eq!(d.data.names[line.col], format!("f2.algo[{i}]"));
            assert_eq!(d.data.values[line.col], [Some(value)]);
            assert!(
                hover_sample(&d.data, line, 2725, &jiff::tz::TimeZone::UTC)
                    .starts_with(&format!("{value:?}   "))
            );
        }
        assert!(title_for_chart(d, 2, true).ends_with("RRI"));
        assert!(title_for_chart(d, 3, true).ends_with("HRV confidence / count"));
        assert_eq!(visible_y_axes(&d.charts[2]), 4);
        assert_eq!(visible_y_axes(&d.charts[3]), 2);
        d.set_linked(true);
        d.charts[2].cursor = Some(2725);
        let hover = Some((17, 2, d.charts[2].number, 0.25));
        assert_eq!(
            chart_readout_cursor(d, 2, 17, hover, (2725, 2726)),
            Some((2725, Some(0.25)))
        );
        assert_eq!(
            chart_readout_cursor(d, 3, 17, hover, (2725, 2726)),
            Some((2725, None))
        );
        assert_eq!(chart_readout_cursor(d, 1, 17, hover, (2725, 2726)), None);
        assert_eq!(chart_readout_cursor(d, 3, 18, hover, (2725, 2726)), None);
        assert_eq!(chart_readout_cursor(d, 3, 17, hover, (2726, 2727)), None);
        assert_eq!(chart_readout_cursor(d, 3, 17, None, (2725, 2726)), None);
        d.set_linked(false);
        assert_eq!(chart_readout_cursor(d, 3, 17, hover, (2725, 2726)), None);
    }
    #[test]
    fn every_gh_function_default_preserves_algorithm_presets_under_four_trace_limit() {
        for id in 0..=u8::MAX {
            let (g, b) = fixture(id, 4, 1);
            let mut tab = FunctionTab::create(g, b, defaults()).unwrap();
            let d = &mut tab.doc;
            assert!(
                d.charts
                    .iter()
                    .all(|c| c.lines.len() <= 4 && c.trace_limit == 4)
            );
            let keys: Vec<_> = d.charts[2..]
                .iter()
                .flat_map(|c| &c.lines)
                .map(|l| d.data.names[l.col].clone())
                .collect();
            assert_eq!(
                keys,
                (0..if id == 2 { 6 } else { 5 })
                    .map(|i| format!("f{id}.algo[{i}]"))
                    .collect::<Vec<_>>()
            );
            assert!(d.begin_chart());
            let draft = d.draft.as_mut().unwrap();
            for col in 0..5 {
                draft.assign(col);
            }
            assert_eq!(draft.lines.len(), 4);
        }
    }
    #[test]
    fn spo2_algorithm_results_appear_in_presets_when_first_packet_is_raw_only() {
        let (g, b) = fixture(6, 4, 1);
        let mut tab = FunctionTab::create(g.clone(), b, defaults()).unwrap();
        let algorithm = tab.doc.charts[2..]
            .iter()
            .flat_map(|c| &c.lines)
            .map(|t| t.col)
            .collect::<Vec<_>>();
        assert_eq!(algorithm.len(), 5);
        for col in &algorithm {
            assert_eq!(tab.doc.data.values[*col], [None]);
        }
        let (complete, mut b) = fixture(6, 12, 2);
        let mut update = g;
        update.cursor = 2;
        update.fields = complete.fields;
        Arc::make_mut(&mut b.records[0])
            .gh
            .as_mut()
            .unwrap()
            .channel_mask = update.channel_mask;
        tab.update(update, b, defaults());
        assert_eq!(
            tab.doc.charts[2..]
                .iter()
                .flat_map(|c| &c.lines)
                .map(|t| t.col)
                .collect::<Vec<_>>(),
            algorithm
        );
        for (i, col) in algorithm.into_iter().enumerate() {
            assert_eq!(tab.doc.data.names[col], format!("f6.algo[{i}]"));
            assert!(tab.doc.data.values[col][0].is_none());
            assert!(tab.doc.data.values[col][1].is_some());
        }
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
        assert_eq!(tab.doc.data.x.len(), MAX_SAMPLES);
        assert_eq!(tab.received, 2199);
        assert_eq!(tab.doc.data.x.last(), Some(&2199));
        tab.freeze();
        let (g, b) = fixture(2, 2, 2200);
        tab.update(g, b, defaults());
        assert_eq!(tab.doc.data.x.last(), Some(&2199));
    }
}
