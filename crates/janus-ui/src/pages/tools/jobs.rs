//! Read-only sample queue: the UI never obtains a device writer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Segment {
    VerifiedFixture,
    TextOnly,
    Incomplete,
    OrphanIndex,
    Corrupt,
    UnknownVersion,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Index {
    tx: bool,
    offset: usize,
    length: usize,
    ms: u64,
}
const RAW: [u8; 6] = [0xe4, 0xb8, 0x41, 0xad, 0xff, 0];
const INDEX: [Index; 3] = [
    Index {
        tx: false,
        offset: 0,
        length: 2,
        ms: 0,
    },
    Index {
        tx: true,
        offset: 2,
        length: 1,
        ms: 10,
    },
    Index {
        tx: false,
        offset: 3,
        length: 3,
        ms: 20,
    },
];
/// Read-only view of a validated prefix. Neither the buffer nor an adapter is mutable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadOnlyReplay {
    count: usize,
}
fn verified_prefix(version: u8, bytes: &[u8], index: &[Index]) -> usize {
    if version != 1 {
        return 0;
    }
    let mut offset = 0;
    let mut ms = 0;
    for (i, record) in index.iter().enumerate() {
        let Some(end) = record.offset.checked_add(record.length) else {
            return i;
        };
        if record.length == 0 || record.offset != offset || end > bytes.len() || record.ms < ms {
            return i;
        }
        ms = record.ms;
        offset = end;
    }
    index.len()
}
impl Segment {
    pub fn replay(self) -> Result<ReadOnlyReplay, &'static str> {
        if self == Self::TextOnly {
            return Err("文本仅供阅读：RX 中 · TX A，不含可验证的字节边界。");
        }
        let mut records = INDEX;
        if self == Self::Corrupt {
            records[2].length = 4;
        }
        let count = verified_prefix(
            if self == Self::UnknownVersion { 2 } else { 1 },
            if self == Self::OrphanIndex { &[] } else { &RAW },
            if self == Self::Incomplete {
                &[]
            } else {
                &records
            },
        );
        if count == 0 {
            return Err(match self {
                Self::OrphanIndex => "仅有 .idx 索引，缺少配套的 .bin 原始数据，无法回放。",
                Self::Incomplete => "缺少索引，请选择带有配套 .idx 文件的样本。",
                Self::UnknownVersion => "版本不兼容，请选择版本 1 的样本。",
                _ => "未找到可验证的帧，请选择其他样本。",
            });
        }
        Ok(ReadOnlyReplay { count })
    }
}
impl ReadOnlyReplay {
    pub fn partial(self) -> bool {
        self.count != INDEX.len()
    }
    pub fn frame(self, n: usize) -> Option<String> {
        let row = INDEX[..self.count].get(n)?;
        let hex = RAW[row.offset..row.offset + row.length]
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        Some(format!(
            "#{}   {} ms   {}   {hex}",
            n + 1,
            row.ms,
            if row.tx { "TX" } else { "RX" }
        ))
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Queued,
    Running,
    Completed,
    Failed,
    Interrupted,
    Cancelled,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Step {
    #[default]
    Idle,
    Checked,
    Writing,
    Verify,
    Batch {
        current: u8,
        total: u8,
    },
}
pub struct Job {
    pub step: Step,
    pub target: &'static str,
    pub name: &'static str,
    pub state: Phase,
    pub log: &'static str,
    pub safe: bool,
}
impl Job {
    pub fn status(&self) -> &'static str {
        match self.state {
            Phase::Queued => "排队",
            Phase::Running => "运行中",
            Phase::Completed => "已完成",
            Phase::Failed => "失败",
            Phase::Interrupted => "中断",
            Phase::Cancelled => "已取消",
        }
    }
    pub fn cancellable(&self) -> bool {
        self.state == Phase::Queued || self.state == Phase::Running && self.safe
    }
}
pub trait JobApi {
    fn jobs(&self) -> &[Job];
    fn cancel(&mut self, i: usize) -> Result<(), &'static str>;
}
pub struct MockJobs(Vec<Job>);
impl MockJobs {
    pub(super) fn enqueue(&mut self, job: Job) -> Result<usize, &'static str> {
        if self.0.len() >= 64 {
            return Err("模拟队列已满，未创建任务。");
        }
        if self
            .0
            .iter()
            .any(|j| j.target == job.target && matches!(j.state, Phase::Running | Phase::Queued))
        {
            return Err("目标已被占用，请先完成或取消原任务。");
        }
        let i = self.0.len();
        self.0.push(job);
        Ok(i)
    }
    pub(super) fn get_mut(&mut self, index: usize) -> Result<&mut Job, &'static str> {
        self.0.get_mut(index).ok_or("任务不存在。")
    }
}
impl Default for MockJobs {
    fn default() -> Self {
        use Phase::*;
        Self(vec![
            Job {
                step: Step::Idle,
                target: "BLE A",
                name: "固件升级",
                state: Running,
                log: "60% · 写入分片，独占目标，尚未到取消点",
                safe: false,
            },
            Job {
                step: Step::Idle,
                target: "BLE A",
                name: "产测",
                state: Queued,
                log: "0% · 等待固件升级释放目标",
                safe: true,
            },
            Job {
                step: Step::Idle,
                target: "TCP B",
                name: "回环",
                state: Completed,
                log: "100% · 收到 100/100，RTT 8 ms",
                safe: false,
            },
            Job {
                step: Step::Idle,
                target: "UART C",
                name: "产测",
                state: Failed,
                log: "50% · 第 2 项超限，后续未测",
                safe: false,
            },
            Job {
                step: Step::Idle,
                target: "MQTT D",
                name: "批量命令",
                state: Interrupted,
                log: "25% · 离线，不重发",
                safe: false,
            },
            Job {
                step: Step::Idle,
                target: "UART E",
                name: "回环",
                state: Cancelled,
                log: "20% · 已停止，保留结果",
                safe: false,
            },
        ])
    }
}
impl JobApi for MockJobs {
    fn jobs(&self) -> &[Job] {
        &self.0
    }
    fn cancel(&mut self, i: usize) -> Result<(), &'static str> {
        let j = self.0.get_mut(i).ok_or("任务不存在。")?;
        if !j.cancellable() {
            return Err("尚未到安全点或任务已结束。");
        }
        j.state = Phase::Cancelled;
        j.log = "已在安全点取消，不重发。";
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_vectors_and_replay_gate() {
        for x in [
            Segment::TextOnly,
            Segment::Incomplete,
            Segment::OrphanIndex,
            Segment::UnknownVersion,
        ] {
            assert!(x.replay().is_err());
        }
        let prefix = Segment::Corrupt.replay().unwrap();
        assert!(prefix.partial());
        assert!(prefix.frame(1).is_some());
        assert_eq!(prefix.frame(2), None);
        let mut malformed = INDEX;
        malformed[1].length = usize::MAX;
        assert_eq!(verified_prefix(1, &RAW, &malformed), 1);
        let source = Segment::VerifiedFixture.replay().unwrap();
        assert!(source.frame(0).unwrap().contains("RX   E4 B8"));
        assert!(source.frame(1).unwrap().contains("TX   41"));
        assert!(source.frame(2).unwrap().contains("RX   AD FF 00"));
        assert_eq!(source.frame(3), None);
    }
    #[test]
    fn task_cancellation_checks_safe_point() {
        let mut j = MockJobs::default();
        assert!(j.cancel(0).is_err());
        assert!(j.cancel(1).is_ok());
        assert_eq!(j.jobs()[1].state, Phase::Cancelled);
        assert!(j.cancel(1).is_err());
        assert!(j.cancel(77).is_err());
    }
}
