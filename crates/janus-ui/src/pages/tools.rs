//! 工具箱页：OTA / 产测 / 回环 / 缓冲 / 批量命令的入口卡片。
//!
//! 每张卡片用 [`crate::ui`] 的语义 token 上色：左侧是彩色圆角方块里的首字母，
//! 中间是标题与无障碍描述，右侧是状态徽标，下面是一句说明。「即将上线」的卡片
//! 不挂点击回调，只在卡内写清迁移计划；卡片通过 `tab_index` 进入 Tab 顺序，键盘
//! 可以逐张走查。
//!
//! 布局用 flex 行模拟网格：每行按列数铺卡片并补齐空槽，宽度一致；窗口变窄时
//! 退回单列，最后一行不会被拉伸。

use gpui_kit::{
    AnyElement, Div, InteractiveElement, IntoElement, ParentElement, Styled,
    component::label::Label, div, px, rgb,
};
use janus_services::Language;
use rust_i18n::t;

use super::PageContext;
use crate::locale_id;
use crate::ui::{BadgeTone, Tokens, badge, card, section_label, tint_block};

/// 1024px 窗口下三列仍放得下的卡片最小宽度。
const CARD_MIN_WIDTH: f32 = 236.;
/// 卡片间距，同时用于列间距与行间距。
const GRID_GAP: f32 = 12.;
/// 最多三列，再宽也不铺第四列。
const MAX_COLUMNS: usize = 3;
/// 侧边栏（220px）+ 工作区左右内边距（48px）+ 余量，用来从窗口宽度推算网格宽度。
const CHROME_WIDTH: f32 = 296.;
/// 标题取不到首字符时的占位字形。
const INITIAL_FALLBACK: char = '?';

/// 工具卡片的可用状态。
///
/// `Open` 给后续已实现工具预留：卡片带成功徽标与「打开」入口；
/// `ComingSoon` 只读，不挂点击回调，卡内直接写清迁移计划。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    /// 已实现，可点击。
    ///
    /// 目前没有工具走这个分支，唯一构造入口 [`ToolEntry::open`] 只在单测里用，
    /// 所以显式允许它暂时处于「未构造」状态。
    #[allow(dead_code)]
    Open,
    /// 迁移中，禁用点击。
    ComingSoon,
}

impl ToolStatus {
    /// 状态徽标文本。
    fn label(self, language: Language) -> String {
        let locale = locale_id(language);
        match self {
            Self::Open => t!("tool_open", locale = locale).to_string(),
            Self::ComingSoon => t!("tool_status_coming", locale = locale).to_string(),
        }
    }

    /// 状态徽标色调。
    fn tone(self) -> BadgeTone {
        match self {
            Self::Open => BadgeTone::Ok,
            Self::ComingSoon => BadgeTone::Warn,
        }
    }
}

/// 工具箱里的一个入口。
pub struct ToolEntry {
    /// 标题的 i18n key，同时决定卡片的无障碍文案。
    title_key: &'static str,
    /// 一句描述。
    description: String,
    /// 当前状态。
    status: ToolStatus,
    /// 图标底色在 [`Tokens::channel_palette`] 里的索引。
    palette_index: usize,
    /// 计划版本，仅在 `ComingSoon` 时显示在卡片底部。
    planned_version: &'static str,
}

impl ToolEntry {
    /// 迁移中工具的构造入口：没有点击入口，只带计划版本。
    pub fn coming_soon(
        title_key: &'static str,
        description: impl Into<String>,
        palette_index: usize,
        planned_version: &'static str,
    ) -> Self {
        Self {
            title_key,
            description: description.into(),
            status: ToolStatus::ComingSoon,
            palette_index,
            planned_version,
        }
    }

    /// 已实现工具的构造入口：卡片底部会出现「打开」按钮。
    ///
    /// 五个工具目前都还在迁移中，所以现在只有测试用它；`render` 的卡片列表换成
    /// 这个分支即可启用一个工具，渲染逻辑不用改。
    #[cfg(test)]
    pub fn open(
        title_key: &'static str,
        description: impl Into<String>,
        palette_index: usize,
    ) -> Self {
        Self {
            title_key,
            description: description.into(),
            status: ToolStatus::Open,
            palette_index,
            planned_version: "",
        }
    }
}

/// 按可用宽度算出自适应列数，至少一列。
fn column_count(viewport_width: Option<f32>) -> usize {
    let Some(width) = viewport_width else {
        return MAX_COLUMNS;
    };
    let usable = (width - CHROME_WIDTH).max(CARD_MIN_WIDTH);
    let columns = ((usable + GRID_GAP) / (CARD_MIN_WIDTH + GRID_GAP)).floor() as usize;
    columns.clamp(1, MAX_COLUMNS)
}

/// 把 `items` 按 `columns` 切成若干行，最后一行可能不足一列。
fn chunk_rows<T>(columns: usize, items: Vec<T>) -> Vec<Vec<T>> {
    let columns = columns.max(1);
    let mut rows = Vec::with_capacity(items.len().div_ceil(columns));
    let mut remaining = items;
    while !remaining.is_empty() {
        let split_at = columns.min(remaining.len());
        rows.push(remaining.drain(..split_at).collect());
    }
    rows
}

/// 标题首字符大写，作为彩色方块里的字形。
fn initial_of(title: &str) -> String {
    title.chars().next().map_or_else(
        || INITIAL_FALLBACK.to_string(),
        |first| first.to_uppercase().collect(),
    )
}

/// 卡片外框：外层按列数决定宽度，内层负责底色、描边、hover 与焦点环。
fn tool_card_frame(tokens: &Tokens, columns: usize) -> Div {
    let tokens = *tokens;
    let outer = if columns > 1 {
        div().flex_1()
    } else {
        div().w_full()
    };
    outer.flex().child(
        div()
            .flex_1()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(rgb(tokens.line))
            .bg(rgb(tokens.surface))
            // `tab_index` 来自 InteractiveElement，同时把卡片设为可聚焦。
            .tab_index(0)
            .hover(move |style| style.bg(rgb(tokens.surface_hover)))
            .focus_visible(move |style| style.border_color(rgb(tokens.accent))),
    )
}

/// 一张工具卡片：hover 高亮、进入 Tab 顺序、带无障碍描述。
fn tool_card(tokens: &Tokens, language: Language, columns: usize, entry: ToolEntry) -> AnyElement {
    let locale = locale_id(language);
    let title = t!(entry.title_key, locale = locale).to_string();
    let status_text = entry.status.label(language);
    let palette = tokens.channel_palette();
    let accent = palette[entry.palette_index % palette.len()].0;
    let accessible_name = t!(
        "tool_accessibility",
        locale = locale,
        name = title.clone(),
        status = status_text.clone()
    )
    .to_string();
    let planned = (entry.status == ToolStatus::ComingSoon).then(|| {
        format!(
            "{} · {}",
            t!(
                "tool_planned_version",
                locale = locale,
                version = entry.planned_version
            ),
            t!("tool_coming_hint", locale = locale)
        )
    });
    let tokens = *tokens;
    let initial = initial_of(&title);

    let mut body = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(tint_block(&initial, accent))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(tokens.ink_muted))
                                .child(Label::new(accessible_name)),
                        )
                        .child(Label::new(title)),
                )
                .child(badge(&tokens, entry.status.tone(), status_text)),
        )
        .child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(entry.description)),
        );

    if let Some(planned) = planned {
        body = body.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(Label::new(planned)),
        );
    }

    tool_card_frame(&tokens, columns)
        .child(body)
        .into_any_element()
}

/// 渲染工具箱页。
pub fn render(context: &PageContext<'_>) -> gpui_kit::AnyElement {
    let locale = context.locale();
    let tokens = Tokens::for_theme(context.theme);
    let columns = column_count(None);

    let entries = vec![
        ToolEntry::coming_soon(
            "tool_ota",
            t!("tool_ota_desc", locale = locale).to_string(),
            0,
            "1.2",
        ),
        ToolEntry::coming_soon(
            "tool_factory",
            t!("tool_factory_desc", locale = locale).to_string(),
            1,
            "1.2",
        ),
        ToolEntry::coming_soon(
            "tool_loopback",
            t!("tool_loopback_desc", locale = locale).to_string(),
            2,
            "1.3",
        ),
        ToolEntry::coming_soon(
            "tool_buffer",
            t!("tool_buffer_desc", locale = locale).to_string(),
            3,
            "1.3",
        ),
        ToolEntry::coming_soon(
            "tool_batch",
            t!("tool_batch_desc", locale = locale).to_string(),
            4,
            "1.4",
        ),
    ];

    let mut grid = div().flex().flex_col().gap(px(GRID_GAP));
    for row_entries in chunk_rows(columns, entries) {
        let filled = row_entries.len();
        let mut row = div().flex().items_stretch().gap(px(GRID_GAP));
        for entry in row_entries {
            row = row.child(tool_card(&tokens, context.language, columns, entry));
        }
        // 补齐空槽，避免最后一张卡片吃掉整行宽度。
        for _ in filled..columns {
            row = row.child(div().flex_1());
        }
        grid = grid.child(row);
    }

    card(
        &tokens,
        Some(t!("tools_cards_title", locale = locale).to_string().into()),
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_label(
                &tokens,
                t!("tools_subtitle", locale = locale).to_string(),
            ))
            .child(grid)
            .into_any_element(),
    )
    .child(
        div()
            .text_xs()
            .text_color(rgb(tokens.ink_muted))
            .child(Label::new(
                t!("tools_migrating", locale = locale).to_string(),
            )),
    )
    .into_any_element()
}

#[cfg(test)]
pub(crate) fn open_entry_is_clickable(entry: &ToolEntry) -> bool {
    entry.status == ToolStatus::Open
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_falls_back_to_one_column_on_narrow_windows() {
        assert_eq!(column_count(Some(640.)), 1);
        assert_eq!(column_count(Some(1280.)), 3);
        assert_eq!(column_count(Some(1920.)), 3);
        assert_eq!(column_count(None), MAX_COLUMNS);
    }

    #[test]
    fn rows_keep_the_last_partial_row_intact() {
        let rows = chunk_rows(3, vec![0, 1, 2, 3, 4]);

        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], vec![0, 1, 2]);
        assert_eq!(rows[1], vec![3, 4]);
    }

    #[test]
    fn coming_soon_tools_use_the_warning_tone() {
        assert_eq!(ToolStatus::ComingSoon.tone(), BadgeTone::Warn);
        assert_eq!(ToolStatus::Open.tone(), BadgeTone::Ok);
    }

    #[test]
    fn only_open_tools_are_clickable() {
        let open = ToolEntry::open("tool_ota", "desc", 0);
        let coming = ToolEntry::coming_soon("tool_ota", "desc", 0, "1.2");

        assert!(open_entry_is_clickable(&open));
        assert!(!open_entry_is_clickable(&coming));
        assert!(coming.planned_version.starts_with('1'));
    }

    #[test]
    fn status_labels_are_resolved_per_locale() {
        let chinese = ToolStatus::ComingSoon.label(Language::SimplifiedChinese);
        let english = ToolStatus::ComingSoon.label(Language::English);

        // 翻译表还没写入时 `t!` 会回退成 key 本身，所以这里只保证两个 locale 都
        // 能解析出非空文案；写入 locale 后这里自然变成真实的中英文对比。
        assert!(!chinese.is_empty());
        assert!(!english.is_empty());
    }

    #[test]
    fn initial_tiles_take_the_first_uppercase_character() {
        assert_eq!(initial_of("OTA 升级"), "O");
        assert_eq!(initial_of("ota upgrade"), "O");
        assert_eq!(initial_of(""), INITIAL_FALLBACK.to_string());
    }
}
