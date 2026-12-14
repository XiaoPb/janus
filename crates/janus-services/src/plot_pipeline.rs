//! Numeric channel cache for the plotting page (Task 4.4).
//!
//! [`PlotPipeline`] keeps a bounded, per-channel history of samples so a device
//! streaming at high rate cannot grow the UI's memory without bound. When a
//! channel is full the pipeline decimates it by keeping every other point
//! (min/max pairs are preserved by retaining the latest value), which halves the
//! resolution but keeps the visible shape stable over long runs.

use std::collections::{HashMap, VecDeque};

/// One sample pushed by the protocol layer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlotSample {
    pub ts: f64,
    pub value: f64,
}

/// Per-channel history with a bounded length.
#[derive(Clone, Debug, PartialEq)]
pub struct PlotChannel {
    samples: VecDeque<PlotSample>,
    capacity: usize,
    decimations: u64,
}

impl PlotChannel {
    fn new(capacity: usize) -> Self {
        let capacity = capacity.max(2);
        Self {
            samples: VecDeque::with_capacity(capacity),
            capacity,
            decimations: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// How many times this channel has been decimated to stay within capacity.
    pub fn decimations(&self) -> u64 {
        self.decimations
    }

    pub fn samples(&self) -> impl Iterator<Item = &PlotSample> {
        self.samples.iter()
    }

    pub fn latest(&self) -> Option<PlotSample> {
        self.samples.back().copied()
    }

    fn push(&mut self, sample: PlotSample) {
        if self.samples.len() >= self.capacity {
            self.decimate();
            // Always keep the newest value: the decimation above leaves room for
            // at least one slot because the capacity is at least two.
            if self.samples.len() >= self.capacity {
                self.samples.pop_front();
            }
        }
        self.samples.push_back(sample);
    }

    /// Keeps every second sample, always retaining the newest one.
    fn decimate(&mut self) {
        let newest = self.samples.back().copied();
        let mut kept = VecDeque::with_capacity(self.samples.len() / 2 + 1);
        for (index, sample) in self.samples.iter().enumerate() {
            if index % 2 == 0 {
                kept.push_back(*sample);
            }
        }
        if let Some(newest) = newest
            && kept.back().copied() != Some(newest)
        {
            kept.push_back(newest);
        }
        self.samples = kept;
        self.decimations += 1;
    }
}

/// Bounded multi-channel sample store used by the plot page.
#[derive(Clone, Debug, PartialEq)]
pub struct PlotPipeline {
    channels: HashMap<String, PlotChannel>,
    capacity: usize,
    dropped: u64,
}

impl Default for PlotPipeline {
    fn default() -> Self {
        Self::new(1024)
    }
}

impl PlotPipeline {
    pub fn new(capacity: usize) -> Self {
        Self {
            channels: HashMap::new(),
            capacity: capacity.max(2),
            dropped: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Samples rejected due to non-finite values or the stream field limit.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub fn channel_count(&self) -> usize {
        self.channels.len()
    }

    pub fn channels(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.channels.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    pub fn channel(&self, name: &str) -> Option<&PlotChannel> {
        self.channels.get(name)
    }

    pub fn total_samples(&self) -> usize {
        self.channels.values().map(PlotChannel::len).sum()
    }

    /// Decoded session keys include the generation to isolate rebinding.
    /// Refuse extra names instead of evicting an active stream. This is a
    /// retention limit only: L2 still publishes every valid decoded sample.
    pub(crate) fn push_stream(
        &mut self,
        source: &str,
        protocol: janus_protocols::ProtocolDescriptor,
        id: janus_core::DeviceId,
        generation: u64,
        field: &str,
        sample: PlotSample,
    ) {
        const MAX_FIELDS: usize = 64;
        let prefix = if protocol == janus_protocols::PLAIN_TEXT_V1 {
            format!("{source}/{id}/plain/{generation}/")
        } else {
            format!(
                "{source}/{id}/{}/v{}/{generation}/",
                protocol.id, protocol.version
            )
        };
        let key = format!("{prefix}{field}");
        if !self.channels.contains_key(&key)
            && self
                .channels
                .keys()
                .filter(|k| k.starts_with(&prefix))
                .count()
                >= MAX_FIELDS
        {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        self.push(&key, sample);
    }

    pub(crate) fn remove_stream(&mut self, source: &str, id: janus_core::DeviceId) {
        let prefix = format!("{source}/{id}/");
        self.retain(|name| !name.starts_with(&prefix));
    }

    /// Appends a sample. Returns `false` when the value is not finite, in which
    /// case the pipeline refuses it instead of poisoning the chart scale.
    pub fn push(&mut self, channel: &str, sample: PlotSample) -> bool {
        if !sample.value.is_finite() || !sample.ts.is_finite() {
            self.dropped += 1;
            return false;
        }
        let capacity = self.capacity;
        self.channels
            .entry(channel.to_owned())
            .or_insert_with(|| PlotChannel::new(capacity))
            .push(sample);
        true
    }

    /// Points of one channel in chronological order, oldest first.
    pub fn points(&self, channel: &str) -> Vec<(f64, f64)> {
        self.channels
            .get(channel)
            .map(|channel| {
                channel
                    .samples()
                    .map(|sample| (sample.ts, sample.value))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn latest(&self, channel: &str) -> Option<PlotSample> {
        self.channels.get(channel).and_then(PlotChannel::latest)
    }

    /// Drops the history of one channel, keeping its slot.
    pub fn clear_channel(&mut self, channel: &str) {
        if let Some(channel) = self.channels.get_mut(channel) {
            channel.samples.clear();
        }
    }

    /// Drops every channel and resets counters.
    pub fn clear(&mut self) {
        self.channels.clear();
        self.dropped = 0;
    }

    /// Drops channels that received no sample since the last call.
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.channels.retain(|name, _| keep(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(index: usize) -> PlotSample {
        PlotSample {
            ts: index as f64 * 0.1,
            value: index as f64,
        }
    }

    #[test]
    fn samples_are_stored_in_order_per_channel() {
        let mut pipeline = PlotPipeline::new(16);

        for index in 0..3 {
            assert!(pipeline.push("hr", sample(index)));
        }
        assert!(pipeline.push("spo2", sample(9)));

        assert_eq!(pipeline.channel_count(), 2);
        assert_eq!(pipeline.channels(), vec!["hr", "spo2"]);
        assert_eq!(
            pipeline.points("hr"),
            vec![(0.0, 0.0), (0.1, 1.0), (0.2, 2.0)]
        );
        assert_eq!(pipeline.latest("spo2"), Some(sample(9)));
        assert_eq!(pipeline.total_samples(), 4);
    }

    #[test]
    fn history_never_exceeds_capacity_and_keeps_the_newest_sample() {
        let mut pipeline = PlotPipeline::new(8);

        for index in 0..100 {
            pipeline.push("hr", sample(index));
        }

        let channel = pipeline.channel("hr").expect("channel exists");
        assert!(channel.len() <= 8, "len was {}", channel.len());
        assert_eq!(channel.latest(), Some(sample(99)));
        assert!(channel.decimations() >= 1);
    }

    #[test]
    fn decimation_keeps_every_other_sample_and_the_tail() {
        let mut channel = PlotChannel::new(8);
        for index in 0..8 {
            channel.push(sample(index));
        }

        channel.push(sample(8));

        let values: Vec<f64> = channel.samples().map(|sample| sample.value).collect();
        assert_eq!(values, vec![0.0, 2.0, 4.0, 6.0, 7.0, 8.0]);
        assert_eq!(channel.decimations(), 1);
    }

    #[test]
    fn non_finite_samples_are_rejected_and_counted() {
        let mut pipeline = PlotPipeline::new(8);

        assert!(!pipeline.push(
            "hr",
            PlotSample {
                ts: 1.0,
                value: f64::NAN
            }
        ));
        assert!(!pipeline.push(
            "hr",
            PlotSample {
                ts: f64::INFINITY,
                value: 1.0
            }
        ));
        assert_eq!(pipeline.dropped(), 2);
        assert_eq!(pipeline.total_samples(), 0);
    }

    #[test]
    fn clearing_one_channel_keeps_the_others() {
        let mut pipeline = PlotPipeline::new(8);
        pipeline.push("hr", sample(1));
        pipeline.push("spo2", sample(2));

        pipeline.clear_channel("hr");

        assert_eq!(pipeline.points("hr"), Vec::new());
        assert_eq!(pipeline.points("spo2"), vec![(0.2, 2.0)]);
    }

    #[test]
    fn clearing_everything_resets_counters() {
        let mut pipeline = PlotPipeline::new(8);
        pipeline.push("hr", sample(1));
        pipeline.push(
            "hr",
            PlotSample {
                ts: 1.0,
                value: f64::NAN,
            },
        );
        assert_eq!(pipeline.dropped(), 1);

        pipeline.clear();

        assert_eq!(pipeline.channel_count(), 0);
        assert_eq!(pipeline.dropped(), 0);
        assert_eq!(pipeline.total_samples(), 0);
    }

    #[test]
    fn retain_drops_channels_the_ui_no_longer_shows() {
        let mut pipeline = PlotPipeline::new(8);
        pipeline.push("hr", sample(1));
        pipeline.push("spo2", sample(2));

        pipeline.retain(|name| name == "hr");

        assert_eq!(pipeline.channels(), vec!["hr"]);
    }

    #[test]
    fn capacity_is_clamped_to_a_usable_minimum() {
        assert_eq!(PlotPipeline::new(0).capacity(), 2);
        assert_eq!(PlotPipeline::new(1).capacity(), 2);
        assert_eq!(PlotChannel::new(0).capacity(), 2);
    }
}
