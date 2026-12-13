//! Read-only sample queue: the UI never obtains a device writer.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Segment {
    VerifiedFixture,
    TextOnly,
    Incomplete,
    Corrupt,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ReadOnlyReplay(&'static [&'static str]);
impl Segment {
    pub fn replay(self) -> Result<ReadOnlyReplay, &'static str> {
        match self {
            Self::VerifiedFixture => Ok(ReadOnlyReplay(&[
                "0 ms   RX   48 69",
                "40 ms   TX   4F 4B",
                "80 ms   RX   0A",
            ])),
            Self::TextOnly => Err("文本仅供阅读：RX Hi · TX OK，不含可验证的字节边界。"),
            Self::Incomplete => Err("清单或索引不完整，不能回放。"),
            Self::Corrupt => Err("示例校验不符，已拒绝回放。"),
        }
    }
}
impl ReadOnlyReplay {
    pub fn frame(self, n: usize) -> Option<&'static str> {
        self.0.get(n).copied()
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
pub struct Job {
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
impl Default for MockJobs {
    fn default() -> Self {
        use Phase::*;
        Self(vec![
            Job {
                target: "BLE A",
                name: "固件升级",
                state: Running,
                log: "60% · 写入分片，独占目标，尚未到取消点",
                safe: false,
            },
            Job {
                target: "BLE A",
                name: "产测",
                state: Queued,
                log: "0% · 等待固件升级释放目标",
                safe: true,
            },
            Job {
                target: "TCP B",
                name: "回环",
                state: Completed,
                log: "100% · 收到 100/100，RTT 8 ms",
                safe: false,
            },
            Job {
                target: "UART C",
                name: "产测",
                state: Failed,
                log: "50% · 第 2 项超限，后续未测",
                safe: false,
            },
            Job {
                target: "MQTT D",
                name: "批量命令",
                state: Interrupted,
                log: "25% · 离线，不重发",
                safe: false,
            },
            Job {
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
        for x in [Segment::TextOnly, Segment::Incomplete, Segment::Corrupt] {
            assert!(x.replay().is_err());
        }
        let source = Segment::VerifiedFixture.replay().unwrap();
        assert!(source.frame(1).unwrap().contains("TX"));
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
