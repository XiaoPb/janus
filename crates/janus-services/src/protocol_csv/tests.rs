use super::*;
use janus_protocols::{gh_rpc::Sample, profile, session::SessionRegistry};
use std::{fs, thread};
fn profile() -> Arc<Profile> {
    Arc::new(profile::builtin("gh-rpc").unwrap())
}
fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "janus-csv-{}-{}-{name}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&dir).unwrap();
    dir
}
fn binding() -> StreamBinding {
    StreamBinding {
        device_id: 1,
        generation: 1,
        transport: crate::TransportType::Tcp,
        protocol: *SessionRegistry::DESCRIPTORS
            .iter()
            .find(|p| p.id == "gh-rpc")
            .unwrap(),
    }
}
fn row(n: u32) -> StructuredEvent {
    StructuredEvent::RpcSample(Sample {
        id: Some(1),
        frame_cnt: n,
        timestamp: Some(u64::MAX),
        rawdata: vec![0, -22],
        ..Default::default()
    })
}
fn finish(m: &Monitor) -> ProtocolCsvStatus {
    let start = Instant::now();
    while !m.finished() {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::yield_now();
    }
    m.status()
}
#[test]
fn rpc_integer_round_trip_layout_and_crash_tail_salvage() {
    let dir = temp("rpc");
    let p = profile();
    let (mut sink, m) = Sink::start(&dir, binding(), p.clone(), &[1], "").unwrap();
    sink.offer(&StructuredEvent::RpcSample(Sample::default()), 0);
    sink.offer(&row(u32::MAX), 0);
    let mut change = row(0);
    if let StructuredEvent::RpcSample(ref mut s) = change {
        s.rawdata.push(42)
    }
    sink.offer(&change, 1);
    sink.stop(None);
    let result = finish(&m);
    assert_eq!((result.files.len(), result.synced), (2, 2));
    assert_eq!(result.missing_function, 1);
    let original = fs::read_to_string(&result.files[0]).unwrap();
    let cells = original
        .lines()
        .nth(2)
        .unwrap()
        .split(',')
        .collect::<Vec<_>>();
    assert_eq!(cells.len(), 176);
    assert_eq!(cells[0], u64::MAX.to_string());
    assert_eq!(cells[1], u32::MAX.to_string());
    assert_eq!(&cells[77..80], ["0", "-22", "0"]);
    assert!(cells.iter().all(|c| !c.is_empty()));
    let partial = dir.join("input.csv.partial");
    let output = dir.join("recovered.csv");
    // Older partials stay untouched, but new exports normalize blanks.
    let legacy = original.replacen(",-22,0,", ",-22,,", 1);
    assert_ne!(legacy, original);
    let broken = format!("{legacy}123,2,");
    fs::write(&partial, &broken).unwrap();
    let plan = &p.functions.iter().find(|f| f.id == 1).unwrap().csv;
    assert_eq!(recover_complete_rows(&partial, &output, plan).unwrap(), 1);
    assert_eq!(fs::read_to_string(&output).unwrap(), original);
    assert_eq!(fs::read_to_string(&partial).unwrap(), broken);
    assert!(recover_complete_rows(&partial, &output, plan).is_err());
    fs::remove_file(&output).unwrap();
    fs::write(&partial, format!("{original}1,=1+2\r\n")).unwrap();
    assert!(recover_complete_rows(&partial, &output, plan).is_err());
    assert!(!output.exists());
    fs::remove_file(partial).unwrap();
    for file in result.files {
        fs::remove_file(file).unwrap();
    }
    fs::remove_dir(dir.join("HR")).unwrap();
    fs::remove_dir(dir).unwrap();
}
#[test]
fn rpc_interleaved_functions_keep_source_and_rows_separate() {
    let dir = temp("rpc-interleaved");
    let mut b = binding();
    b.device_id = 2;
    let sources = ["TCP-127.0.0.1-p9000", "TCP-127.0.0.1-p9001"];
    let (mut first, a) = Sink::start_with_session(
        &dir,
        binding(),
        None,
        profile(),
        &[0, 1, 2, 3],
        "Sensor",
        Some(sources[0]),
    )
    .unwrap();
    let (mut second, b) = Sink::start_with_session(
        &dir,
        b,
        None,
        profile(),
        &[0, 1, 2, 3],
        "Sensor",
        Some(sources[1]),
    )
    .unwrap();
    for cycle in 0..3 {
        for id in [1, 3, 2, 0] {
            for (index, sink) in [&mut first, &mut second].into_iter().enumerate() {
                sink.offer(
                    &StructuredEvent::RpcSample(Sample {
                        id: Some(id),
                        frame_cnt: 100 * (index as u32 + 1) + 10 * u32::from(id) + cycle,
                        timestamp: Some(u64::from(cycle)),
                        rawdata: vec![42],
                        ..Default::default()
                    }),
                    u64::from(cycle),
                );
            }
        }
    }
    first.stop(None);
    second.stop(None);
    let results = [finish(&a), finish(&b)];
    for (index, result) in results.iter().enumerate() {
        assert_eq!(result.error, None);
        assert_eq!((result.files.len(), result.synced), (4, 12));
        for (id, name) in ["ADT", "HR", "SPO2", "HRV"].into_iter().enumerate() {
            assert_eq!(result.by_function[&(id as u8)], 3);
            let path = result
                .files
                .iter()
                .find(|p| p.parent() == Some(dir.join(name).as_path()))
                .unwrap();
            let filename = path.file_name().unwrap().to_str().unwrap();
            assert!(
                filename.starts_with(&format!("{name}-Sensor-GH-RPC-{}-", sources[index])),
                "{filename}"
            );
            assert!(!filename.contains("-s0002"));
            let contents = fs::read_to_string(path).unwrap();
            let frames: Vec<u32> = contents
                .lines()
                .skip(2)
                .map(|line| line.split(',').nth(1).unwrap().parse().unwrap())
                .collect();
            let start = 100 * (index as u32 + 1) + 10 * id as u32;
            assert_eq!(frames, [start, start + 1, start + 2]);
        }
    }
    for result in results {
        for path in result.files {
            fs::remove_file(path).unwrap();
        }
    }
    for name in ["ADT", "HR", "SPO2", "HRV"] {
        fs::remove_dir(dir.join(name)).unwrap();
    }
    fs::remove_dir(dir).unwrap();
}

#[test]
fn saturated_channel_closes_at_first_gap_and_never_blocks() {
    let (tx, rx) = flume::bounded(1);
    let state = Arc::new(Mutex::new(ProtocolCsvStatus {
        active: true,
        ..Default::default()
    }));
    let mut sink = Sink {
        key: None,
        tx: Some(tx),
        state: state.clone(),
        profile: Some(profile()),
        selected: vec![1],
        simple_skip_tail: false,
        since: Instant::now(),
    };
    for i in 0..3 {
        sink.offer(&row(i), 0)
    }
    let status = state.lock().unwrap();
    assert_eq!(
        (status.queued, status.first_gap, status.active),
        (1, Some(2), false)
    );
    assert!(status.error.is_some());
    assert_eq!(status.failure, Some(CaptureFailure::Backlog));
    assert_eq!(rx.len(), 1);
    assert!(
        Row::reserve(
            0,
            0,
            Vec::with_capacity(MAX_BYTES / size_of::<Option<i128>>())
        )
        .is_none()
    );
}
#[test]
fn file_in_place_of_root_reports_failure_without_publish() {
    let dir = temp("failed");
    let (mut sink, m) = Sink::start(&dir, binding(), profile(), &[1], "").unwrap();
    fs::remove_dir(&dir).unwrap();
    File::create_new(&dir).unwrap();
    sink.offer(&row(7), 0);
    sink.stop(None);
    let result = finish(&m);
    assert!(result.error.is_some());
    assert!(result.files.is_empty());
    assert_eq!(result.first_gap, Some(1));
    assert!(matches!(result.failure, Some(CaptureFailure::Io(_))));
    assert_eq!(fs::metadata(&dir).unwrap().len(), 0);
    fs::remove_file(dir).unwrap();
}
#[test]
fn absolute_delta_and_fragment_flags_do_not_change_layout() {
    let absolute = layout_3220(3, 7, 3);
    assert_eq!(absolute, layout_3220(3, 7, 1));
    assert_eq!(absolute, layout_3220(3, 7, 1 | 0x38));
    assert_ne!(absolute, layout_3220(3, 7, 5));
    assert_ne!(absolute, layout_3220(3, 3, 1));
    assert_ne!(absolute, layout_3220(5, 7, 1));
}

#[test]
fn late_collision_is_publication_failure_not_an_invented_gap() {
    let dir = temp("publish");
    let (mut sink, m) = Sink::start(&dir, binding(), profile(), &[1], "").unwrap();
    sink.offer(&row(5), 0);
    let start = Instant::now();
    while m.status().written == 0 {
        assert!(start.elapsed() < Duration::from_secs(3));
        thread::yield_now()
    }
    let partial = fs::read_dir(dir.join("HR"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let final_path = partial.with_extension("");
    File::create_new(&final_path)
        .unwrap()
        .write_all(b"prior")
        .unwrap();
    sink.stop(None);
    let status = finish(&m);
    assert_eq!(status.synced, 1);
    assert!(status.publish_failed);
    assert!(status.error.is_some());
    assert_eq!(status.first_gap, None);
    assert_eq!(fs::read(&final_path).unwrap(), b"prior");
    assert_eq!(fs::read_to_string(&partial).unwrap().lines().count(), 3);
    fs::remove_file(final_path).unwrap();
    fs::remove_file(partial).unwrap();
    fs::remove_dir(dir.join("HR")).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn settings_and_function_directories_are_lazy() {
    let parent = temp("settings");
    let root = parent.join("Documents").join("Janus");
    let (mut sink, m) = Sink::start(&root, binding(), profile(), &[1, 2], "").unwrap();
    assert_eq!(m.status().root, root);
    assert!(!root.exists());
    sink.offer(&StructuredEvent::RpcSample(Sample::default()), 0);
    assert!(!root.exists());
    sink.offer(&row(1), 0);
    sink.stop(None);
    let result = finish(&m);
    assert_eq!(result.error, None);
    assert_eq!(result.files.len(), 1);
    assert_eq!(result.files[0].parent(), Some(root.join("HR").as_path()));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
    fs::remove_file(&result.files[0]).unwrap();
    fs::remove_dir(root.join("HR")).unwrap();
    fs::remove_dir(root).unwrap();
    fs::remove_dir(parent.join("Documents")).unwrap();
    fs::remove_dir(parent).unwrap();
}

#[test]
#[cfg(any(windows, unix))]
fn function_directory_must_not_be_a_link() {
    let root = temp("linked");
    let target = temp("target");
    let hr = root.join("HR");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&target, &hr).unwrap();
    #[cfg(windows)]
    if let Err(e) = std::os::windows::fs::symlink_dir(&target, &hr) {
        fs::remove_dir(root).unwrap();
        fs::remove_dir(target).unwrap();
        assert_eq!(e.raw_os_error(), Some(1314));
        return;
    }
    assert!(naming::reserve(&root, 0, 1, "gh-uprotocol", 1, "HR", 1).is_err());
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    #[cfg(windows)]
    fs::remove_dir(hr).unwrap();
    #[cfg(unix)]
    fs::remove_file(hr).unwrap();
    fs::remove_dir(root).unwrap();
    fs::remove_dir(target).unwrap();
}

#[test]
fn writer_rotates_before_plot_cell_budget_and_keeps_order() {
    let dir = temp("plot-budget");
    let data_dir = dir.join("DATA");
    let width = MAX_PLOT_COLUMNS;
    let header = (0..width)
        .map(|n| format!("C{n}"))
        .collect::<Vec<_>>()
        .join(",")
        + "\r\n";
    let state = Arc::new(Mutex::new(ProtocolCsvStatus::default()));
    let mut worker = Worker {
        key: None,
        device: naming::device_key("fixture", 1),
        root: dir.clone(),
        headers: BTreeMap::from([(1, ("Data".into(), header.clone(), width))]),
        binding: binding(),
        start: 1_800_000_000_000,
        state: state.clone(),
        open: BTreeMap::new(),
    };
    let rows = MAX_PLOT_CELLS / width;
    for i in 0..rows {
        let mut values = vec![Some(0); width];
        values[0] = Some(i as i128);
        worker.write(Row::reserve(1, 0, values).unwrap()).unwrap();
    }
    worker.close(1).unwrap();
    let status = state.lock().unwrap();
    assert_eq!((status.written, status.synced), (rows as u64, rows as u64));
    assert_eq!(status.files.len(), 2);
    let mut at = 0;
    for path in &status.files {
        assert_eq!(path.parent(), Some(data_dir.as_path()));
        let raw = fs::read_to_string(path).unwrap();
        assert!(raw.len() <= MAX_PLOT_CSV_BYTES);
        assert_eq!(raw.lines().next(), Some(header.trim_end()));
        let count = raw.lines().count();
        assert!(count * width <= MAX_PLOT_CELLS);
        assert!(count - 1 <= MAX_PLOT_ROWS);
        for row in raw.lines().skip(1) {
            assert_eq!(row.split_once(',').unwrap().0.parse::<usize>().unwrap(), at);
            at += 1;
        }
        fs::remove_file(path).unwrap();
    }
    assert_eq!(at, rows);
    fs::remove_dir(data_dir).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn oversized_record_reports_first_gap_and_publishes_previous_row() {
    let dir = temp("oversized-record");
    let data_dir = dir.join("DATA");
    let state = Arc::new(Mutex::new(ProtocolCsvStatus {
        active: true,
        queued: 2,
        ..Default::default()
    }));
    let worker = Worker {
        key: None,
        device: naming::device_key("fixture", 1),
        root: dir.clone(),
        headers: BTreeMap::from([(0, ("Data".into(), "TimeMs,Field,Value,Text\r\n".into(), 4))]),
        binding: binding(),
        start: 1_800_000_000_000,
        state: state.clone(),
        open: BTreeMap::new(),
    };
    let (tx, rx) = flume::bounded(2);
    tx.send(Row::simple(SimpleCell::Numeric(1, "k".into(), 1.0)).unwrap())
        .unwrap();
    tx.send(
        Row::simple(SimpleCell::Text(
            2,
            "k".into(),
            "x".repeat(MAX_PLOT_CSV_BYTES),
        ))
        .unwrap(),
    )
    .unwrap();
    drop(tx);
    worker.run(rx);
    let status = state.lock().unwrap();
    assert!(status.finished);
    assert_eq!(status.failure, Some(CaptureFailure::SegmentBudget));
    assert_eq!(status.first_gap, Some(2));
    assert_eq!((status.written, status.synced), (1, 1));
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].parent(), Some(data_dir.as_path()));
    assert_eq!(
        fs::read_to_string(&status.files[0]).unwrap(),
        "TimeMs,Field,Value,Text\r\n1,k,1,\r\n"
    );
    fs::remove_file(&status.files[0]).unwrap();
    fs::remove_dir(data_dir).unwrap();
    fs::remove_dir(dir).unwrap();
}

#[test]
fn csv_incident_first_failure_is_stable() {
    let mut status = ProtocolCsvStatus::default();
    record_failure(
        &mut status,
        None,
        CaptureFailure::Backlog,
        "first".into(),
        None,
    );
    let first = status.error.clone().unwrap();
    assert!(first.starts_with("first [J"));
    record_failure(
        &mut status,
        None,
        CaptureFailure::Transport,
        "second".into(),
        None,
    );
    assert_eq!(status.failure, Some(CaptureFailure::Backlog));
    assert_eq!(status.error.as_deref(), Some(first.as_str()));
}
