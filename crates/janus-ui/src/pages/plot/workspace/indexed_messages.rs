//! Localized presentation of the indexed CSV service's error messages.
//! The service remains UI-language independent. Translate only exact known
//! messages/patterns; unknown errors and unexpected input retain their detail.

pub(super) fn zh(message: &str) -> Option<String> {
    let fixed = match message {
        "CSV operation canceled." => "已取消 CSV 操作。",
        "CSV export canceled." | "capture export cancelled" => "已取消 CSV 导出。",
        "CSV file changed since indexing; select it again."
        | "CSV file changed while indexing; select it again." => {
            "CSV 文件已变更，请重新选择并建立索引。"
        }
        "CSV exceeds the indexed source byte limit." => "CSV 超过 1 GiB 索引限制。",
        "CSV exceeds the indexed row limit." => "CSV 超过 1000 万行限制。",
        "CSV cell limit." | "CSV exceeds the indexed cell limit." => "CSV 超过 1 亿单元格限制。",
        "CSV sparse index allocation failed." => "无法分配 CSV 索引内存。",
        "CSV sparse index exceeds its memory budget." => "CSV 索引超过 32 MiB 内存预算。",
        "CSV requires UTF-8." => "CSV 文件必须使用 UTF-8 编码。",
        "CSV files cannot contain NUL bytes." => "CSV 文件不能包含 NUL 字节。",
        "CSV metadata exceeds its byte limit." => "CSV 元数据超过字节限制。",
        "CSV skip rows exceed the file." => "跳过行数超过 CSV 文件范围。",
        "CSV contains no records." => "CSV 文件没有记录。",
        "CSV contains no data records." => "CSV 文件没有数据记录。",
        "CSV X column is out of range." => "CSV 的 X 轴列超出范围。",
        "CSV X extent exceeds the supported exact range." => {
            "CSV 的 X 轴范围超出精确值的支持范围。"
        }
        "Invalid CSV sample rate." => "CSV 采样率无效。",
        "Select a numeric X column." => "请选择数字 X 轴列。",
        "Select at least one numeric CSV column." => "请至少选择一列 CSV 数值。",
        "Select a regular CSV file." => "请选择普通 CSV 文件。",
        "Select an absolute local CSV file." => "请选择绝对路径的本地 CSV 文件。",
        "CSV reader does not open network shares." => "CSV 读取器不支持网络共享路径。",
        "CSV reader failed." => "CSV 读取失败。",
        "Invalid indexed plot query." => "CSV 索引绘图查询无效。",
        "Indexed CSV returned an invalid trace set." => "CSV 索引返回了无效的曲线集合。",
        "Indexed CSV shifted coordinate overflow." => "CSV 索引的偏移坐标溢出。",
        "Indexed CSV statistics count overflow." => "CSV 索引的统计计数溢出。",
        "Indexed CSV returned a coordinate outside the view." => "CSV 索引返回了视图范围外的坐标。",
        "Indexed CSV trace result missing." => "CSV 索引的曲线查询结果缺失。",
        "CSV view is still loading" => "CSV 正在加载。",
        "CSV preview is unavailable" => "CSV 预览不可用。",
        "CSV preview contains an invalid record." => "CSV 预览包含无效记录。",
        "CSV preview exceeds the display limit." => "CSV 预览超过显示限制。",
        "CSV preview has no header." => "CSV 预览缺少表头。",
        "CSV preview row count does not match the selection." => "CSV 预览行数与选择范围不符。",
        "CSV export column is missing." => "CSV 导出列缺失。",
        "CSV header exceeds the preview byte limit; save the full selection instead." => {
            "CSV 表头超过预览字节限制，请保存完整选择范围。"
        }
        "CSV statistics exceed the preview byte limit; save the full selection instead." => {
            "CSV 统计数据超过预览字节限制，请保存完整选择范围。"
        }
        "CSV preview byte limit" => "CSV 超过预览字节限制。",
        "CSV preview encoding failed." => "CSV 预览编码失败。",
        "CSV range statistics unavailable." => "CSV 选区统计数据不可用。",
        "CSV raw X field is missing." => "CSV 缺少原始 X 轴字段。",
        "Invalid CSV display sampling rate." => "CSV 显示采样率无效。",
        "Invalid indexed CSV export selection." => "CSV 索引导出选区无效。",
        "indexed CSV export exceeds 4 GiB output limit" => "CSV 导出超过 4 GiB 输出限制。",
        "invalid export filename" | "invalid export filename or extension" => {
            "导出文件名或扩展名无效。"
        }
        "missing export directory" => "缺少导出目录。",
        "CSV requires a local drive path" | "CSV requires a local disk" => {
            "CSV 必须使用本地磁盘路径。"
        }
        "invalid CSV root" => "CSV 目录路径无效。",
        "not a plain local CSV directory" => "CSV 导出要求普通本地目录。",
        "cannot reserve export temporary" => "无法创建导出临时文件。",
        "export temporary changed; not publishing or removing it" => {
            "导出临时文件已变更，未发布或删除该文件。"
        }
        "export temporary changed; not removing it" => "导出临时文件已变更，未删除该文件。",
        "export destination identity changed; not removing it" => {
            "导出目标文件身份已变更，未删除该文件。"
        }
        // Dynamic diagnostics and unsupported messages are handled below.
        _ => return dynamic(message),
    };
    Some(fixed.to_owned())
}

// Source positions are decimal ASCII integers. Keep their spelling exactly;
// do not parse into a machine word, sort, rebase or drop a location.
fn digits(s: &str) -> Option<&str> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then_some(s)
}
fn one<'a>(message: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    digits(message.strip_prefix(prefix)?.strip_suffix(suffix)?)
}
fn take<'a>(s: &'a str, delimiter: &str) -> Option<(&'a str, &'a str)> {
    let (value, rest) = s.split_once(delimiter)?;
    Some((digits(value)?, rest))
}
fn two<'a>(
    message: &'a str,
    prefix: &str,
    between: &str,
    suffix: &str,
) -> Option<(&'a str, &'a str)> {
    let (a, rest) = take(message.strip_prefix(prefix)?, between)?;
    Some((a, digits(rest.strip_suffix(suffix)?)?))
}
fn located_cell<'a>(message: &'a str, prefix: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let (line, rest) = take(message.strip_prefix(prefix)?, ", column ")?;
    let (column, rest) = take(rest, " (data row ")?;
    Some((line, column, digits(rest.strip_suffix(").")?)?))
}
fn width(message: &str) -> Option<(&str, &str, &str, &str)> {
    let (line, rest) = take(message.strip_prefix("CSV physical line ")?, " (data row ")?;
    let (row, rest) = take(rest, "): expected ")?;
    let (expected, rest) = take(rest, " columns, found ")?;
    Some((line, row, expected, digits(rest.strip_suffix('.')?)?))
}
fn dynamic(message: &str) -> Option<String> {
    if let Some((line, row, expected, found)) = width(message) {
        return Some(format!(
            "CSV 第 {line} 物理行（数据第 {row} 行）：应为 {expected} 列，实际为 {found} 列。"
        ));
    }
    if let Some((line, row)) = two(
        message,
        "CSV X values are not nondecreasing at physical line ",
        " (data row ",
        ").",
    ) {
        return Some(format!(
            "CSV 第 {line} 物理行（数据第 {row} 行）：X 轴值出现下降，必须按非递减顺序排列。"
        ));
    }
    if let Some((line, column, row)) = located_cell(message, "CSV invalid X at physical line ") {
        return Some(format!(
            "CSV 第 {line} 物理行（数据第 {row} 行）第 {column} 列：X 轴值无效。"
        ));
    }
    if let Some((line, column, row)) = located_cell(message, "CSV invalid number at physical line ")
    {
        return Some(format!(
            "CSV 第 {line} 物理行（数据第 {row} 行）第 {column} 列：数值无效。"
        ));
    }
    if let Some((line, column)) = two(
        message,
        "CSV invalid or duplicate header at physical line ",
        ", column ",
        ".",
    ) {
        return Some(format!(
            "CSV 第 {line} 物理行第 {column} 列：表头无效或重复。"
        ));
    }
    if let Some(column) = one(message, "CSV invalid/reused selected column ", ".") {
        return Some(format!("CSV 所选第 {column} 列无效或重复使用。"));
    }
    if let Some(line) = one(message, "CSV physical line ", " exceeds 512 columns.") {
        return Some(format!("CSV 第 {line} 物理行超过 512 列。"));
    }
    if let Some(line) = one(
        message,
        "CSV record at physical line ",
        " exceeds the record byte limit.",
    ) {
        return Some(format!("CSV 第 {line} 物理行的记录超过字节限制。"));
    }
    for (prefix, detail) in [
        (
            "CSV requires UTF-8 at physical line ",
            "必须使用 UTF-8 编码",
        ),
        ("CSV unclosed quote at physical line ", "引号未闭合"),
        ("CSV misplaced quote at physical line ", "引号位置无效"),
        ("CSV contains NUL at physical line ", "包含 NUL 字节"),
    ] {
        if let Some(line) = one(message, prefix, ".") {
            return Some(format!("CSV 第 {line} 物理行：{detail}。"));
        }
    }
    // Preserve the originating OS diagnostic (and its code) verbatim.
    for (prefix, detail) in [
        ("Could not open CSV: ", "无法打开 CSV"),
        ("Could not identify CSV: ", "无法识别 CSV 文件身份"),
        (
            "export was published but temporary cleanup failed: ",
            "导出文件已发布，但临时文件清理失败",
        ),
    ] {
        if let Some(rest) = message.strip_prefix(prefix).filter(|s| !s.is_empty()) {
            return Some(format!("{detail}：{rest}"));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::zh;

    #[test]
    fn translates_exact_source_positions_and_reasons() {
        for (message, translated) in [
            (
                "CSV X values are not nondecreasing at physical line 100003 (data row 100000).",
                "CSV 第 100003 物理行（数据第 100000 行）：X 轴值出现下降，必须按非递减顺序排列。",
            ),
            (
                "CSV physical line 42 (data row 39): expected 4 columns, found 7.",
                "CSV 第 42 物理行（数据第 39 行）：应为 4 列，实际为 7 列。",
            ),
            (
                "CSV invalid number at physical line 53, column 12 (data row 50).",
                "CSV 第 53 物理行（数据第 50 行）第 12 列：数值无效。",
            ),
            (
                "CSV invalid X at physical line 904, column 2 (data row 901).",
                "CSV 第 904 物理行（数据第 901 行）第 2 列：X 轴值无效。",
            ),
            (
                "CSV invalid or duplicate header at physical line 3, column 9.",
                "CSV 第 3 物理行第 9 列：表头无效或重复。",
            ),
            (
                "CSV invalid/reused selected column 512.",
                "CSV 所选第 512 列无效或重复使用。",
            ),
            (
                "CSV physical line 15 exceeds 512 columns.",
                "CSV 第 15 物理行超过 512 列。",
            ),
            (
                "CSV record at physical line 3 exceeds the record byte limit.",
                "CSV 第 3 物理行的记录超过字节限制。",
            ),
            (
                "CSV unclosed quote at physical line 5.",
                "CSV 第 5 物理行：引号未闭合。",
            ),
            (
                "CSV misplaced quote at physical line 6.",
                "CSV 第 6 物理行：引号位置无效。",
            ),
            (
                "CSV requires UTF-8 at physical line 7.",
                "CSV 第 7 物理行：必须使用 UTF-8 编码。",
            ),
            (
                "CSV contains NUL at physical line 8.",
                "CSV 第 8 物理行：包含 NUL 字节。",
            ),
            (
                "Could not open CSV: Access is denied. (os error 5)",
                "无法打开 CSV：Access is denied. (os error 5)",
            ),
            ("CSV export canceled.", "已取消 CSV 导出。"),
            ("capture export cancelled", "已取消 CSV 导出。"),
        ] {
            assert_eq!(zh(message).as_deref(), Some(translated), "{message}");
        }
    }

    #[test]
    fn malformed_or_unknown_diagnostics_are_not_swallowed() {
        for message in [
            "CSV X values are not nondecreasing at physical line ? (data row 2).",
            "CSV physical line 32 (data row 9): expected 3 columns, found 7. trailing reason",
            "CSV invalid number at physical line 12, column -1 (data row 4).",
            "CSV invalid number at physical line 12, column 1 (data row ).",
            "CSV unclosed quote at physical line 2. Different reason.",
            "Could not open CSV: ",
            "Unrecognized CSV error.",
        ] {
            assert_eq!(zh(message), None, "{message}");
        }
    }
}
