//! Bounded stop-and-wait echo benchmark. The caller owns the session and clock.
//! Drive from a worker, not the UI thread; all times are relative to run start.
use std::time::Duration;

#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub packet_size: usize,
    pub packet_count: u32,
    pub interval: Duration,
    pub timeout: Duration,
    pub budget: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum InvalidPlan {
    PacketSize,
    PacketCount,
    Timing,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Stop {
    Complete,
    Cancelled,
    Deadline,
    TransportError,
}

#[derive(Debug)]
pub struct Report {
    pub stop: Stop,
    pub elapsed: Duration,
    pub sent_bytes: u64,
    pub verified_bytes: u64,
    pub sent_packets: u32,
    pub mismatches: u32,
    pub timeouts: u32,
    /// (sequence, round-trip time) for exact matches only.
    pub samples: Vec<(u32, Duration)>,
}

impl Report {
    fn rate(&self, bytes: u64) -> Option<f64> {
        (!self.elapsed.is_zero()).then(|| bytes as f64 / self.elapsed.as_secs_f64())
    }

    pub fn tx_bytes_per_second(&self) -> Option<f64> {
        self.rate(self.sent_bytes)
    }
    pub fn verified_bytes_per_second(&self) -> Option<f64> {
        self.rate(self.verified_bytes)
    }

    /// Fraction of fully transmitted packets without a verified echo, including interrupted waits.
    pub fn loss_fraction(&self) -> Option<f64> {
        (self.sent_packets != 0)
            .then(|| 1.0 - self.samples.len() as f64 / f64::from(self.sent_packets))
    }

    /// Min, mean and max estimated one-way latency (half RTT).
    pub fn latency(&self) -> Option<(Duration, Duration, Duration)> {
        let times = self.samples.iter().map(|(_, rtt)| *rtt);
        Some((
            times.clone().min()? / 2,
            times.clone().sum::<Duration>() / self.samples.len() as u32 / 2,
            times.max()? / 2,
        ))
    }
}

/// A single, explicitly supplied exchange. Adapters must observe cancellation and
/// absolute deadlines during I/O, release any temporary subscriptions on return,
/// and never retain a reference to the reusable payload. No retries are implicit.
pub trait Driver {
    fn elapsed(&self) -> Duration;
    fn cancelled(&self) -> bool;
    /// Wait until the requested time or cancellation.
    fn wait_until(&mut self, at: Duration);
    /// Return actual bytes accepted and a complete framed echo (or failure).
    /// Never buffer more than packet length + 1; reject oversized frames.
    fn exchange(&mut self, packet: &[u8], deadline: Duration) -> (usize, Reply);
}

pub enum Reply {
    Echo(Vec<u8>),
    Timeout,
    Cancelled,
    Error,
}

pub struct LoopbackTesterTool;

impl LoopbackTesterTool {
    pub fn run(plan: Plan, driver: &mut impl Driver) -> Result<Report, InvalidPlan> {
        if !(12..=65536).contains(&plan.packet_size) {
            return Err(InvalidPlan::PacketSize);
        }
        if !(1..=100_000).contains(&plan.packet_count)
            || plan.packet_size as u64 * u64::from(plan.packet_count) > 64 * 1024 * 1024
        {
            return Err(InvalidPlan::PacketCount);
        }
        if plan.timeout.is_zero()
            || plan.budget.is_zero()
            || plan.budget > Duration::from_secs(3600)
            || plan.interval > plan.budget
            || plan.timeout > plan.budget
        {
            return Err(InvalidPlan::Timing);
        }
        let mut packet = vec![0x5a; plan.packet_size];
        let mut report = Report {
            stop: Stop::Complete,
            elapsed: Duration::ZERO,
            sent_bytes: 0,
            verified_bytes: 0,
            sent_packets: 0,
            mismatches: 0,
            timeouts: 0,
            samples: Vec::new(),
        };
        for sequence in 0..plan.packet_count {
            if sequence != 0 && !plan.interval.is_zero() && !driver.cancelled() {
                let at = (report.elapsed + plan.interval).min(plan.budget);
                driver.wait_until(at);
            }
            let start = driver.elapsed();
            if driver.cancelled() {
                report.stop = Stop::Cancelled;
                break;
            }
            if start >= plan.budget {
                report.stop = Stop::Deadline;
                break;
            }
            packet[..4].copy_from_slice(&sequence.to_le_bytes());
            packet[4..12].copy_from_slice(&(start.as_nanos() as u64).to_le_bytes());
            let deadline = (start + plan.timeout).min(plan.budget);
            let (written, reply) = driver.exchange(&packet, deadline);
            report.elapsed = driver.elapsed();
            report.sent_bytes += written.min(packet.len()) as u64;
            if written == packet.len() {
                report.sent_packets += 1;
            }
            if driver.cancelled() || matches!(reply, Reply::Cancelled) {
                report.stop = Stop::Cancelled;
                break;
            }
            if written != packet.len() || matches!(reply, Reply::Error) || report.elapsed < start {
                report.stop = Stop::TransportError;
                break;
            }
            match reply {
                Reply::Echo(bytes) if report.elapsed < deadline => {
                    if bytes == packet {
                        report.verified_bytes += written as u64;
                        report.samples.push((sequence, report.elapsed - start));
                    } else {
                        report.mismatches += 1;
                    }
                }
                _ => report.timeouts += 1,
            }
            if report.elapsed >= plan.budget {
                report.stop = Stop::Deadline;
                break;
            }
        }
        report.elapsed = driver.elapsed();
        Ok(report)
    }
}

#[cfg(test)]
mod tests;
