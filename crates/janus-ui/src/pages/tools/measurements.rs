//! Read-only previews. These are the same fixtures as the simulated jobs.
use super::{Tokens, kv_row, labels::label};
use crate::ui::design::space;
use gpui_kit::*;

struct Check {
    name: [&'static str; 2],
    limit: u8,
    measured: u8,
}

impl Check {
    fn passed(&self) -> bool {
        self.measured <= self.limit
    }
}

const CHECKS: [Check; 2] = [
    Check {
        name: ["噪声", "Noise"],
        limit: 10,
        measured: 7,
    },
    Check {
        name: ["偏差", "Deviation"],
        limit: 5,
        measured: 8,
    },
];

fn columns(cells: [SharedString; 4], color: Option<u32>) -> Div {
    let mut row = div()
        .flex()
        .items_center()
        .gap(px(space::SM))
        .py(px(space::XS))
        .text_sm();
    for (index, text) in cells.into_iter().enumerate() {
        let mut cell = div().flex_1().min_w_0().child(text);
        if index > 0 {
            cell = cell.text_right();
        }
        if index == 3
            && let Some(rgb_value) = color
        {
            cell = cell.text_color(rgb(rgb_value));
        }
        row = row.child(cell);
    }
    row
}

// This is a fixed mock fixture, not a YAML loader or a command executor.
pub(super) fn batch(t: &Tokens, en: bool) -> Div {
    let tr = |s| label(en, s);
    let [header, query, check] = if en {
        [
            ["Step", "Action", "Parameter", "Expected"],
            ["01", "Query status", "Timeout: 1000 ms", "Response"],
            ["02", "Check response", "Step 1 result", "Assertion passes"],
        ]
    } else {
        [
            ["步骤", "操作", "参数", "预期结果"],
            ["01", "查询状态", "超时：1000 ms", "收到响应"],
            ["02", "断言响应", "步骤 1 的结果", "断言通过"],
        ]
    };
    let table = div()
        .flex()
        .flex_col()
        .child(
            columns(header.map(Into::into), None)
                .text_color(rgb(t.ink_muted))
                .border_b_1()
                .border_color(rgb(t.line)),
        )
        .child(columns(query.map(Into::into), None))
        .child(columns(check.map(Into::into), None));
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(kv_row(t, tr("目标"), tr("消息端 03")))
        .child(kv_row(
            t,
            if en { "Mock script" } else { "模拟脚本" },
            tr("test.yaml · 3 轮上限"),
        ))
        .child(table)
        .child(kv_row(
            t,
            if en { "On failure" } else { "失败策略" },
            if en {
                "Stop remaining rounds"
            } else {
                "停止后续轮次"
            },
        ))
}

pub(super) fn factory(t: &Tokens, en: bool) -> Div {
    let tr = |s| label(en, s);
    let headers = if en {
        ["Item", "Limit", "Measured", "Verdict"]
    } else {
        ["项目", "目标", "实测", "判定"]
    };
    let mut table = div().flex().flex_col().child(
        columns(headers.map(Into::into), None)
            .text_color(rgb(t.ink_muted))
            .border_b_1()
            .border_color(rgb(t.line)),
    );
    for check in &CHECKS {
        let (verdict, color) = if check.passed() {
            (if en { "Passed" } else { "通过" }, t.ok)
        } else {
            (tr("失败"), t.danger)
        };
        table = table.child(columns(
            [
                check.name[usize::from(en)].into(),
                format!("≤ {}", check.limit).into(),
                check.measured.to_string().into(),
                verdict.into(),
            ],
            Some(color),
        ));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(kv_row(t, tr("目标"), tr("模拟板 01")))
        .child(kv_row(t, tr("计划"), tr("bench.ini · 目录未选择")))
        .child(table)
        .child(kv_row(t, tr("复测 / CSV"), tr("未测 · 未导出")))
}

pub(super) fn loopback(t: &Tokens, en: bool) -> Div {
    let tr = |s| label(en, s);
    // The fixture reports one RTT value, not a per-packet distribution.
    // Do not infer an interval from throughput or invent timing samples.
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(kv_row(t, tr("目标"), tr("回环端 02")))
        .child(kv_row(t, tr("序号 / 包长"), "1–100 · 64 B"))
        .child(kv_row(t, tr("吞吐 / 超时"), tr("6.4 kB/s · 0 次")))
        .child(kv_row(t, tr("丢包"), "0 / 100 · 0%"))
        .child(kv_row(t, "RTT", tr("8 ms · 单程 4 ms 为估算")))
        .child(kv_row(
            t,
            if en {
                "RTT min / avg / max (ms)"
            } else {
                "RTT 最小 / 平均 / 最大 (ms)"
            },
            if en {
                "No per-packet samples"
            } else {
                "无逐包样本"
            },
        ))
}

#[cfg(test)]
mod tests {
    use super::{CHECKS, Check};
    #[test]
    fn factory_verdict_uses_inclusive_limit() {
        assert!(CHECKS[0].passed());
        assert!(!CHECKS[1].passed());
        assert!(
            Check {
                measured: 5,
                ..CHECKS[1]
            }
            .passed()
        );
    }
}
