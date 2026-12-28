//! App-side analysis of one already delimited measurement, before display
//! projection. No interpolation, no implicit zeroes and no automatic writes.
use super::{
    Item,
    profile::{Channel, Chip, Pathway, Profile, Step},
};
use janus_protocols::session::StructuredEvent;
use serde::Serialize;
use std::collections::VecDeque;

#[derive(Default, Clone, Copy)]
struct Cell {
    raw: Option<i32>,
    ipd: Option<i32>,
    led: Option<f64>,
}
#[derive(Serialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Invalid {
    MissingRaw,
    FlatSignal,
    MissingGain,
    MissingCurrent,
    InvalidCurrent,
    NonFinite,
}
#[derive(Serialize, Debug)]
pub struct Analysis {
    pub item: Item,
    pub unit: String,
    pub frames: usize,
    pub duplicates: usize,
    pub gaps: usize,
    pub channels: Vec<Channel>,
    pub invalid: Vec<Option<Invalid>>,
}
pub struct Window {
    chip: Chip,
    step: Step,
    noise: bool,
    minimum: usize,
    skip: usize,
    continuous: bool,
    data: Vec<Vec<Cell>>,
    gh3036_slot: Option<u32>,
    gh3220_mask: Option<u32>,
    recent: VecDeque<(u32, Option<u64>)>,
    frames: usize,
    duplicates: usize,
    gaps: usize,
    tail: usize,
    failed: bool,
}
impl Window {
    pub fn new(profile: &Profile, item: Item) -> Result<Self, String> {
        if profile.pathway == Pathway::Mcu || matches!(item, Item::ChipInit | Item::ChipUid) {
            return Err("App measurement required".into());
        }
        let step = profile
            .steps
            .iter()
            .find(|s| s.item == item)
            .ok_or("disabled item")?;
        let noise = matches!(item, Item::BaseNoise | Item::PpgNoise);
        let config = &step.compute;
        let minimum = config.min_number.unwrap_or(100) as usize;
        let skip = config.skip_number.unwrap_or(if noise { 200 } else { 0 }) as usize;
        let channels = step.thresholds.len();
        if channels == 0
            || minimum == 0
            || (minimum + skip) * channels > 1_000_000
            || minimum + skip > 100_000
            || (noise && (config.sample_rate_hz.unwrap_or(100) < 2 || minimum < 2))
        {
            return Err("invalid or oversized collection window".into());
        }
        Ok(Self {
            chip: profile.chip,
            step: step.clone(),
            noise,
            minimum,
            skip,
            continuous: config.is_continuous.unwrap_or(noise),
            data: vec![vec![]; channels],
            gh3036_slot: None,
            gh3220_mask: None,
            recent: VecDeque::new(),
            frames: 0,
            duplicates: 0,
            gaps: 0,
            tail: 0,
            failed: false,
        })
    }
    pub fn ready(&self) -> bool {
        !self.failed
            && self.frames >= self.skip + self.minimum
            && (!self.continuous || self.tail >= self.minimum)
    }
    pub fn push(&mut self, event: &StructuredEvent) -> Result<(), String> {
        if self.failed {
            return Err("window invalidated".into());
        }
        let result = self.accept(event);
        self.failed = result.is_err();
        result
    }
    fn accept(&mut self, event: &StructuredEvent) -> Result<(), String> {
        let n = self.data.len();
        let (seq, ts, channels) = match (self.chip, event) {
            (_, StructuredEvent::Diagnostic(_)) => return Err("decoder error".into()),
            (Chip::Gh3036, StructuredEvent::RpcSample(s)) if s.id == Some(6) => {
                // Missing slot metadata is itself part of the first frame's
                // layout. Do not infer channel identities from AGC values.
                if self.frames != 0 && self.gh3036_slot != s.slot_cfg {
                    return Err("GH3036 slot configuration changed during measurement".into());
                }
                self.gh3036_slot = s.slot_cfg;
                if s.rawdata.len() > n || s.ipd_pa.len() > n {
                    return Err("GH3036 sample exceeds configured channel count".into());
                }
                let fs = s.agc_info.first().map(|&(a, _)| (a >> 16) & 255);
                let cells = (0..n)
                    .map(|i| {
                        let led = s.agc_info.get(i).zip(fs).map(|(&(a, b), fs)| {
                            let tenths = |code: u32| 10 * (code & 255) * fs / 255;
                            f64::from(tenths(a >> 24) + tenths(b)) / 10.
                        });
                        Cell {
                            raw: s.rawdata.get(i).copied(),
                            ipd: s.ipd_pa.get(i).copied(),
                            led,
                        }
                    })
                    .collect::<Vec<_>>();
                (s.frame_cnt, s.timestamp, cells)
            }
            (Chip::Gh3220, StructuredEvent::GhSample(s)) if s.function_id == 0 => {
                // Field indices are ordinals within the channel mask. Equal
                // channel counts alone do not preserve sample identity.
                let mask = s.header.channel_mask;
                if *self.gh3220_mask.get_or_insert(mask) != mask {
                    return Err("GH3220 channel mask changed during measurement".into());
                }
                let mut cells = vec![Cell::default(); n];
                for (key, &value) in s.fields.iter().map(|(k, v)| (k, v)) {
                    let Some((kind, index)) = key.strip_suffix(']').and_then(|s| s.split_once('['))
                    else {
                        continue;
                    };
                    if !matches!(kind, "f0.raw" | "f0.algo") {
                        continue;
                    }
                    let i = index.parse::<usize>().map_err(|_| "invalid channel")?;
                    let Some(cell) = cells.get_mut(i) else {
                        continue;
                    };
                    let slot = if kind == "f0.raw" {
                        &mut cell.raw
                    } else {
                        &mut cell.ipd
                    };
                    if !value.is_finite()
                        || value.fract() != 0.
                        || value < i32::MIN as f64
                        || value > i32::MAX as f64
                        || slot.replace(value as i32).is_some()
                    {
                        return Err("invalid or duplicate channel".into());
                    }
                }
                // 0B lacks calibrated LED full scale. Never interpret relative
                // drive codes as milliamps when the YAML calibration is absent.
                (u32::from(s.frame_id), None, cells)
            }
            _ => return Ok(()),
        };
        if self.chip == Chip::Gh3036 && self.recent.contains(&(seq, ts)) {
            self.duplicates += 1;
            return Ok(());
        }
        if self.frames >= 100_000 || (self.frames + 1) * n > 1_000_000 {
            return Err("collection limit exceeded".into());
        }
        if let Some(&(last, _)) = self.recent.back() {
            let expected = match self.chip {
                Chip::Gh3036 => last.wrapping_add(1),
                Chip::Gh3220 => u32::from((last as u8).wrapping_add(1)),
            };
            if seq != expected {
                self.gaps += 1;
                self.tail = 0
            }
        }
        self.recent.push_back((seq, ts));
        if self.recent.len() > 16 {
            self.recent.pop_front();
        }
        self.frames += 1;
        self.tail += 1;
        for (column, cell) in self.data.iter_mut().zip(channels) {
            column.push(cell)
        }
        Ok(())
    }
    fn metric(&self, column: &[Cell]) -> Result<f64, Invalid> {
        let c = &self.step.compute;
        if self.noise {
            let raw = column
                .iter()
                .map(|v| v.raw.map(f64::from))
                .collect::<Option<Vec<_>>>()
                .ok_or(Invalid::MissingRaw)?;
            return noise(
                raw,
                self.minimum,
                f64::from(c.sample_rate_hz.unwrap_or(100)),
            );
        }
        let tail = &column[column.len() - self.minimum..];
        let current = tail
            .last()
            .and_then(|v| v.led)
            .or(c.led_current_ma)
            .ok_or(Invalid::MissingCurrent)?;
        if !current.is_finite() || current <= 0. {
            return Err(Invalid::InvalidCurrent);
        }
        let ipd = if let Some(sum) = tail
            .iter()
            .map(|v| v.ipd.map(f64::from))
            .sum::<Option<f64>>()
        {
            sum / self.minimum as f64 / 1000.
        } else {
            let gain = c.gain_k.filter(|g| *g > 0.).ok_or(Invalid::MissingGain)?;
            let raw = tail
                .iter()
                .map(|v| v.raw.map(f64::from))
                .sum::<Option<f64>>()
                .ok_or(Invalid::MissingRaw)?;
            let offset = if self.chip == Chip::Gh3220 {
                8388608.
            } else {
                0.
            };
            (raw / self.minimum as f64 - offset) * UV_PER_CODE / (2. * gain)
        };
        let ctr = ipd / current;
        if ctr.is_finite() {
            Ok(ctr)
        } else {
            Err(Invalid::NonFinite)
        }
    }
    pub fn finish(self) -> Result<Analysis, String> {
        if !self.ready() {
            return Err("incomplete or invalid collection window".into());
        }
        let mut values = vec![];
        let mut invalid = vec![];
        for column in &self.data {
            let result = self.metric(column);
            values.push(result.as_ref().ok().copied());
            invalid.push(result.err());
        }
        Ok(Analysis {
            item: self.step.item,
            unit: self.step.unit.clone(),
            frames: self.frames,
            duplicates: self.duplicates,
            gaps: self.gaps,
            channels: self.step.evaluate(&values)?,
            invalid,
        })
    }
}
const UV_PER_CODE: f64 = 1_800_000. / 8388608.;
fn noise(mut data: Vec<f64>, minimum: usize, rate: f64) -> Result<f64, Invalid> {
    if data.iter().all(|&v| v == data[0]) {
        return Err(Invalid::FlatSignal);
    }
    // Bilinear transform of a seventh-order Butterworth high-pass at 0.5 Hz.
    // Warm the first section with the mean; later sections see zero DC.
    let k = (std::f64::consts::PI * 0.5 / rate).tan();
    let mean = data.iter().sum::<f64>() / data.len() as f64;
    let mut x1 = mean;
    let mut y1 = 0.;
    for x in &mut data {
        let y = (*x - x1 + (1. - k) * y1) / (1. + k);
        x1 = *x;
        y1 = y;
        *x = y;
    }
    for pole in [0.2225209340, 0.6234898019, 0.9009688679] {
        let d = 1. + 2. * pole * k + k * k;
        let (mut a, mut b, mut c, mut e) = (0., 0., 0., 0.);
        for x in &mut data {
            let y =
                (*x - 2. * a + b + 2. * (1. - k * k) * c - (1. - 2. * pole * k + k * k) * e) / d;
            b = a;
            a = *x;
            e = c;
            c = y;
            *x = y;
        }
    }
    let tail = &data[data.len() - minimum..];
    let avg = tail.iter().sum::<f64>() / minimum as f64;
    let sigma = (tail.iter().map(|v| (v - avg).powi(2)).sum::<f64>() / minimum as f64).sqrt();
    if !sigma.is_finite() {
        Err(Invalid::NonFinite)
    } else if sigma <= 0. {
        Err(Invalid::FlatSignal)
    } else {
        Ok(sigma * UV_PER_CODE)
    }
}
pub fn analyze_rx(
    profile: &Profile,
    item: Item,
    mut reader: impl std::io::Read,
) -> Result<Analysis, String> {
    use janus_protocols::session::{Session, SessionRegistry};
    let protocol = match profile.chip {
        Chip::Gh3036 => "gh-rpc",
        Chip::Gh3220 => "gh-uprotocol",
    };
    let Session::Structured(mut decoder) =
        SessionRegistry::open(protocol, 1, None).map_err(|e| e.to_string())?
    else {
        return Err("structured protocol required".into());
    };
    let mut window = Window::new(profile, item)?;
    let mut buf = [0; 4096];
    let mut total = 0;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total += n;
        if total > 8 * 1024 * 1024 {
            return Err("RX exceeds 8 MiB".into());
        }
        for e in decoder.feed(&buf[..n]) {
            window.push(&e)?
        }
    }
    if decoder.finish().is_some() {
        return Err("incomplete frame".into());
    }
    window.finish()
}
#[cfg(test)]
mod tests {
    use super::*;
    use janus_protocols::gh_rpc::Sample;
    fn profile(chip: Chip) -> Profile {
        let (name, mode, uid) = match chip {
            Chip::Gh3036 => ("gh3036", "probe", true),
            Chip::Gh3220 => ("gh3220", "app", false),
        };
        let yaml = format!(
            r#"
project: lab
version: "1"
chip: {name}
compute_mode: {mode}
global: {{default_operator: lt, fail_action: stop}}
tests:
  chip_init: {{mode: 1, enabled: true}}
  chip_uid: {{mode: 2, enabled: {uid}}}
  base_noise: {{mode: 4, enabled: true, channels: 1, unit: uV, compute: {{skip_number: 0}}, global_threshold: {{value: 200}}}}
  lpctr: {{mode: 16, enabled: true, channels: 1, unit: nA/mA, compute: {{min_number: 2, gain_k: 100, led_current_ma: 20}}, global_threshold: {{operator: present}}}}
"#
        );
        Profile::parse(yaml.as_bytes(), chip).unwrap()
    }
    fn rpc(n: u32, x: i32) -> Sample {
        Sample {
            id: Some(6),
            frame_cnt: n,
            rawdata: vec![x],
            ..Default::default()
        }
    }
    #[test]
    fn gh3036_rejects_slot_changes_within_one_test1_window() {
        let p = profile(Chip::Gh3036);
        for (first, second) in [(Some(1), Some(2)), (Some(0), None), (None, Some(0))] {
            let mut window = Window::new(&p, Item::Lpctr).unwrap();
            let sample = |frame_cnt, slot_cfg| {
                StructuredEvent::RpcSample(Sample {
                    slot_cfg,
                    ..rpc(frame_cnt, 100)
                })
            };
            window.push(&sample(0, first)).unwrap();
            assert!(
                window.push(&sample(1, second)).is_err(),
                "{first:?} -> {second:?}"
            );
            assert!(!window.ready());
            assert!(window.finish().is_err());
        }
    }
    #[test]
    fn gh3036_rejects_extra_raw_or_ipd_channels() {
        let p = profile(Chip::Gh3036);
        for (rawdata, ipd_pa) in [(vec![100, 200], vec![]), (vec![100], vec![20, 30])] {
            let mut window = Window::new(&p, Item::Lpctr).unwrap();
            let sample = Sample {
                rawdata,
                ipd_pa,
                ..rpc(0, 100)
            };
            assert!(window.push(&StructuredEvent::RpcSample(sample)).is_err());
            assert!(
                window
                    .push(&StructuredEvent::RpcSample(rpc(1, 100)))
                    .is_err()
            );
        }
    }
    #[test]
    fn gh3036_allows_stable_slots_and_keeps_missing_raw_invalid() {
        let mut p = profile(Chip::Gh3036);
        p.steps
            .iter_mut()
            .find(|s| s.item == Item::BaseNoise)
            .unwrap()
            .compute
            .min_number = Some(2);
        let mut window = Window::new(&p, Item::BaseNoise).unwrap();
        for frame in 0..2 {
            let mut sample = rpc(frame, 100);
            sample.slot_cfg = Some(0);
            if frame == 1 {
                sample.rawdata.clear();
            }
            window.push(&StructuredEvent::RpcSample(sample)).unwrap();
        }
        let result = window.finish().unwrap();
        assert_eq!(result.invalid, [Some(Invalid::MissingRaw)]);
        assert!(!result.channels[0].passed);
    }
    #[test]
    fn noise_reference_wrap_duplicates_and_gaps() {
        let p = profile(Chip::Gh3036);
        let mut w = Window::new(&p, Item::BaseNoise).unwrap();
        for i in 0u32..100 {
            let x =
                (1000. * (std::f64::consts::TAU * 5. * f64::from(i) / 100.).sin()).round() as i32;
            let s = rpc(i.wrapping_sub(10), x);
            for id in [Some(1), None, Some(6), Some(6)] {
                w.push(&StructuredEvent::RpcSample(Sample { id, ..s.clone() }))
                    .unwrap();
            }
        }
        assert!(w.ready());
        let r = w.finish().unwrap();
        assert_eq!((r.frames, r.duplicates, r.gaps), (100, 100, 0));
        assert!((r.channels[0].value.unwrap() - 151.8).abs() < 3.5);
        let mut w = Window::new(&p, Item::BaseNoise).unwrap();
        for i in 0..100 {
            w.push(&StructuredEvent::RpcSample(rpc(i * 2, 50))).unwrap()
        }
        assert!(w.finish().is_err());
        assert_eq!(noise(vec![124.; 100], 100, 100.), Err(Invalid::FlatSignal));
    }
    #[test]
    fn ctr_prefers_ipd_and_actual_led_including_zero_denominator() {
        let p = profile(Chip::Gh3036);
        for (led, expected) in [(10, Some(2.)), (0, None)] {
            let mut w = Window::new(&p, Item::Lpctr).unwrap();
            for i in 0..2 {
                let mut s = rpc(i, 0);
                s.ipd_pa = vec![20_000];
                s.agc_info = vec![(led << 24 | 255 << 16, 0)];
                w.push(&StructuredEvent::RpcSample(s)).unwrap();
            }
            assert_eq!(w.finish().unwrap().channels[0].value, expected);
        }
    }
    #[test]
    fn gh3220_noise_and_ctr_match_independent_numeric_vectors() {
        // These reference values were calculated outside the Janus decoder:
        // seven first-order complex Butterworth poles, and direct arithmetic
        // over the last 100 samples for the RAW and IPD branches.
        let mut p = profile(Chip::Gh3220);
        let noise = p
            .steps
            .iter_mut()
            .find(|s| s.item == Item::BaseNoise)
            .unwrap();
        noise.compute.skip_number = Some(200);
        let ctr = &mut p
            .steps
            .iter_mut()
            .find(|s| s.item == Item::Lpctr)
            .unwrap()
            .compute;
        ctr.min_number = Some(100);
        ctr.led_current_ma = Some(17.);
        ctr.gain_k = Some(120.);
        let frame = |id: u8, i: i32, raw: u32, ipd: Option<i32>| {
            let mut payload = vec![
                id,
                if ipd.is_some() { 2 } else { 0 },
                0,
                0,
                0,
                1,
                0,
                if ipd.is_some() { 11 } else { 6 },
                i as u8,
            ];
            payload.extend(raw.to_be_bytes());
            if let Some(v) = ipd {
                payload.extend([5, 0x80]);
                payload.extend(v.to_le_bytes());
            } else {
                payload.push(0)
            }
            janus_protocols::gh3220::encode_command(0x0b, &payload).unwrap()
        };
        let mut bytes = vec![];
        for i in 0..400 {
            let x = f64::from(i);
            let delta = 200. * (std::f64::consts::TAU * x * 3.5 / 100.).sin()
                + 7. * (x * 0.28).cos()
                + x / 10.;
            bytes.extend(frame(0, i, (8388608 + delta as i32) as u32, None));
            bytes.extend(frame(1, i, 0, None));
        }
        let result = analyze_rx(&p, Item::BaseNoise, bytes.as_slice()).unwrap();
        assert_eq!((result.frames, result.gaps), (400, 0));
        assert!((result.channels[0].value.unwrap() - 30.046941188502064).abs() < 1e-7);
        for (with_ipd, expected) in [(false, 0.7311912143931669), (true, -0.5915588235294118)] {
            bytes.clear();
            for i in 0..150 {
                bytes.extend(frame(
                    0,
                    i,
                    (8388608 + 12700 + 300 * (i % 9)) as u32,
                    with_ipd.then_some(-12345 + 23 * i),
                ));
            }
            let result = analyze_rx(&p, Item::Lpctr, bytes.as_slice()).unwrap();
            assert_eq!(result.frames, 150);
            assert!((result.channels[0].value.unwrap() - expected).abs() < 1e-12);
        }
    }
    #[test]
    fn gh3220_rejects_remapped_channels_but_allows_agc_and_other_functions() {
        let p = profile(Chip::Gh3220);
        let frame = |function, mask, id, x, agc| {
            janus_protocols::gh3220::encode_command(
                0x0b,
                &[
                    function, 4, 0, 0, 0, mask, 0, 10, id, 0, x, 0, 0, 1, agc, 1, 0, 0,
                ],
            )
            .unwrap()
        };
        let pair = |mask| {
            [
                frame(0, 1, 1, 129, 12),
                frame(1, 4, 1, 145, 21),
                frame(0, mask, 2, 130, 46),
            ]
            .concat()
        };
        let r = analyze_rx(&p, Item::Lpctr, pair(1).as_slice()).unwrap();
        assert_eq!((r.frames, r.gaps), (2, 0));
        assert_eq!(r.channels[0].value, Some(5.2734375));
        assert_eq!(
            analyze_rx(&p, Item::Lpctr, pair(2).as_slice()).unwrap_err(),
            "GH3220 channel mask changed during measurement"
        );
    }
    #[test]
    fn raw_0b_function_zero_window_calibration_and_truncation() {
        let mut p = profile(Chip::Gh3220);
        let frame = |id, n, x| {
            janus_protocols::gh3220::encode_command(
                11,
                &[id, 0, 0, 0, 0, 1, 0, 6, n, 0, x, 0, 0, 0],
            )
            .unwrap()
        };
        let mut bytes = [frame(0, 255, 129), frame(1, 8, 90), frame(0, 0, 129)].concat();
        let r = analyze_rx(&p, Item::Lpctr, &bytes[..]).unwrap();
        assert_eq!((r.frames, r.gaps), (2, 0));
        assert_eq!(r.channels[0].value, Some(3.515625));
        p.steps.last_mut().unwrap().compute.led_current_ma = None;
        let r = analyze_rx(&p, Item::Lpctr, &bytes[..]).unwrap();
        assert_eq!(r.invalid, [Some(Invalid::MissingCurrent)]);
        assert!(!r.channels[0].passed);
        bytes.push(0xaa);
        assert!(analyze_rx(&p, Item::Lpctr, &bytes[..]).is_err())
    }
}
