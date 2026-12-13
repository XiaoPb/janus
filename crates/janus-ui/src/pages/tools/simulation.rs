//! Offline device-task rehearsal. No adapter, commands, credentials or files.
use super::{
    Tool,
    Tool::*,
    jobs::{Job, MockJobs, Phase, Step},
};
#[derive(Default)]
pub(super) struct Sim {
    pub checks: [bool; 6],
    pub rounds: u8,

    pub status: Option<&'static str>,
}
impl Sim {
    pub fn eligible(&self, tool: Tool) -> bool {
        tool != Ota || self.checks.iter().all(|b| *b)
    }
    pub fn stage(&mut self, tool: Tool, jobs: &mut MockJobs) -> Result<(), &'static str> {
        if !self.eligible(tool) {
            return Err("请完成全部升级预检。");
        }
        let (target, name) = match tool {
            Ota => ("模拟板 01", "固件升级"),
            Factory => ("模拟板 01", "产测"),
            Loopback => ("回环端 02", "回环"),
            Batch => ("消息端 03", "批量命令"),
            _ => return Err("不支持的模拟任务。"),
        };
        jobs.enqueue(Job {
            step: if tool == Batch {
                Step::Batch {
                    current: 1,
                    total: self.rounds + 1,
                }
            } else {
                Step::Checked
            },
            target,
            name,
            state: Phase::Running,
            log: if tool == Batch {
                ["第 1 轮 / 1", "第 1 轮 / 2", "第 1 轮 / 3"][self.rounds as usize]
            } else {
                "预检通过 · 等待下一步"
            },
            safe: true,
        })?;
        Ok(())
    }
}
impl MockJobs {
    pub fn advance(&mut self, i: usize) -> Result<(), &'static str> {
        let job = self.get_mut(i)?;
        if job.state != Phase::Running {
            return Err("任务已结束。");
        }
        if job.name == "固件升级" && job.step == Step::Checked {
            job.step = Step::Writing;
            job.log = "60% · 模拟写入中，等待分片边界";
            job.safe = false;
            return Ok(());
        }
        if job.step == Step::Writing {
            job.step = Step::Verify;
            job.log = "90% · 分片完成，等待模拟校验";
            job.safe = true;
            return Ok(());
        }
        if let Step::Batch { current, total } = job.step
            && current < total
        {
            job.step = Step::Batch {
                current: current + 1,
                total,
            };
            job.log = match (current + 1, total) {
                (2, 2) => "第 2 轮 / 2",
                (2, 3) => "第 2 轮 / 3",
                _ => "第 3 轮 / 3",
            };
            return Ok(());
        }
        job.state = Phase::Completed;
        job.safe = false;
        job.log = match job.name {
            "固件升级" => "100% · 模拟校验通过，未写入设备",
            "产测" => "100% · 噪声 7 / 偏差 4，均通过",
            "回环" => "100% · 100/100，RTT 8 ms，零超时",
            _ => "100% · 有限轮次完成，断言通过",
        };
        Ok(())
    }
    pub fn interrupt(&mut self, i: usize, fail: bool) -> Result<(), &'static str> {
        let j = self.get_mut(i)?;
        if j.state != Phase::Running {
            return Err("任务已结束。");
        }
        j.state = if fail {
            Phase::Failed
        } else {
            Phase::Interrupted
        };
        j.safe = false;
        j.log = match (fail, j.name) {
            (false, _) => "链路中断 · 保留已完成结果，不自动重发",
            (true, "产测") => "噪声 7 通过；偏差 8 超限；复测未测",
            (true, "批量命令") => "步骤 2 断言失败，停止后续轮次",
            (true, "回环") => "第 7 包超时 · 99/100，丢包 1%",
            _ => "模拟校验失败 · 停止流程，需手动恢复",
        };
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::super::jobs::JobApi;
    use super::*;
    #[test]
    fn batch_snapshots_rounds_and_stops_on_failed_assertion() {
        let mut jobs = MockJobs::default();
        let mut sim = Sim {
            rounds: 2,
            ..Default::default()
        };
        sim.stage(Batch, &mut jobs).unwrap();
        let i = jobs.jobs().len() - 1;
        sim.rounds = 0;
        jobs.advance(i).unwrap();
        assert!(matches!(
            jobs.jobs()[i].step,
            Step::Batch {
                current: 2,
                total: 3
            }
        ));
        jobs.interrupt(i, true).unwrap();
        assert_eq!(jobs.jobs()[i].state, Phase::Failed);
        assert!(jobs.jobs()[i].log.contains("步骤 2"));
        assert!(jobs.advance(i).is_err());
        sim.stage(Batch, &mut jobs).unwrap();
        let j = jobs.jobs().len() - 1;
        jobs.advance(j).unwrap();
        assert_eq!(jobs.jobs()[j].state, Phase::Completed);
    }

    #[test]
    fn simulated_upgrade_reserves_target_only_until_terminal_state() {
        let mut jobs = MockJobs::default();
        let mut sim = Sim::default();
        assert!(sim.stage(Ota, &mut jobs).is_err());
        sim.checks.fill(true);
        sim.stage(Ota, &mut jobs).unwrap();
        let i = jobs.jobs().len() - 1;
        assert!(sim.stage(Factory, &mut jobs).is_err());
        jobs.advance(i).unwrap();
        assert!(jobs.cancel(i).is_err());
        jobs.advance(i).unwrap();
        jobs.cancel(i).unwrap();
        sim.stage(Factory, &mut jobs).unwrap();
        let i = jobs.jobs().len() - 1;
        jobs.interrupt(i, true).unwrap();
        assert!(jobs.jobs()[i].log.contains("未测"));
        assert!(jobs.advance(i).is_err());
        sim.stage(Batch, &mut jobs).unwrap();
        let i = jobs.jobs().len() - 1;
        jobs.interrupt(i, false).unwrap();
        assert_eq!(jobs.jobs()[i].state, Phase::Interrupted);
        assert!(jobs.advance(i).is_err());
    }
}
