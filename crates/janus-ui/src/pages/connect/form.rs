//! Frame-setting controls for the connect page.
//!
//! The page uses segmented buttons rather than dropdowns: every value (eleven
//! baud rates, four widths, three parities, two stop counts) fits on one line
//! each, keeps the current settings visible without opening a menu, and stays
//! reachable through the button's own keyboard activation.
//!
//! Strings and per-option click handlers both arrive from the caller, so this
//! module holds no copy and no app state.

use super::profiles::Profile;
use gpui_kit::{
    App, ClickEvent, Div, ElementId, IntoElement, ParentElement, Styled, Window,
    component::button::Button, component::label::Label, div, px, rgb,
};
use janus_core::SerialFlowControl;
use janus_services::{ConnectParams, Parity};

use super::models::{
    BAUD_RATES, DATA_BIT_OPTIONS, PARITY_OPTIONS, STOP_BIT_OPTIONS, index_of, parity_name,
};
use crate::ui::{Tokens, design::space};
const OPTION_LABEL_WIDTH: f32 = 76.;

/// Click handler for one option button.
pub type Pick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Localized field labels, resolved once per render by the page.
pub struct Labels {
    pub baud_rate: String,
    pub data_bits: String,
    pub parity: String,
    pub stop_bits: String,
    pub flow_control: String,
}

// GPUI Label defaults to a call-site ID. These rows share one render site.
const FRAME_IDS: [&str; 5] = [
    "connect-baud-rate",
    "connect-data-bits",
    "connect-parity",
    "connect-stop-bits",
    "connect-flow-control",
];

/// One labelled row of segmented choices.
struct OptionRow {
    id: &'static str,
    label: String,
    selected: usize,
    choices: Vec<(String, Pick)>,
}

impl OptionRow {
    fn new(id: &'static str, label: String, selected: usize) -> Self {
        Self {
            id,
            label,
            selected,
            choices: Vec::new(),
        }
    }

    fn choice(mut self, text: String, on_pick: Pick) -> Self {
        self.choices.push((text, on_pick));
        self
    }

    /// Renders the row; the selected choice sits on the soft accent surface.
    fn render(self, tokens: &Tokens) -> Div {
        let mut row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(space::XS))
            .child(
                div()
                    .w(px(OPTION_LABEL_WIDTH))
                    .text_sm()
                    .text_color(rgb(tokens.ink_muted))
                    .child(Label::new(self.label).id(self.id)),
            );
        for (index, (text, on_pick)) in self.choices.into_iter().enumerate() {
            let button = crate::ui::regular_button(Button::new(ElementId::Name(
                format!("{}-{index}", self.id).into(),
            )))
            .label(text)
            .compact()
            .on_click(on_pick);
            row = row.child(if index == self.selected {
                div()
                    .flex()
                    .items_center()
                    .rounded(crate::ui::design::corner::MD)
                    .px(px(space::XS))
                    .bg(rgb(tokens.accent_soft))
                    .text_color(rgb(tokens.accent))
                    .child(button)
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .px(px(space::XS))
                    .child(button)
                    .into_any_element()
            });
        }
        row
    }
}

/// Builds the four segmented rows for one frame.
///
/// `pick` turns a chosen frame field into its click handler, so the page keeps
/// ownership of what each option writes back into `JanusApp`.
pub fn frame_rows(
    params: &ConnectParams,
    labels: &Labels,
    locale: &str,
    tokens: &Tokens,
    pick: impl Fn(FrameField) -> Pick,
) -> Vec<Div> {
    let bauds = BAUD_RATES.iter().fold(
        OptionRow::new(
            FRAME_IDS[0],
            labels.baud_rate.clone(),
            index_of(&BAUD_RATES, params.baud_rate),
        ),
        |row, baud| {
            let baud = *baud;
            row.choice(baud.to_string(), pick(FrameField::BaudRate(baud)))
        },
    );
    let widths = DATA_BIT_OPTIONS.iter().fold(
        OptionRow::new(
            FRAME_IDS[1],
            labels.data_bits.clone(),
            index_of(&DATA_BIT_OPTIONS, params.data_bits),
        ),
        |row, bits| {
            let bits = *bits;
            row.choice(bits.to_string(), pick(FrameField::DataBits(bits)))
        },
    );
    let parities = PARITY_OPTIONS.iter().fold(
        OptionRow::new(
            FRAME_IDS[2],
            labels.parity.clone(),
            index_of(&PARITY_OPTIONS, params.parity),
        ),
        |row, parity| {
            let parity = *parity;
            row.choice(
                parity_name(parity, locale),
                pick(FrameField::Parity(parity)),
            )
        },
    );
    let stops = STOP_BIT_OPTIONS.iter().fold(
        OptionRow::new(
            FRAME_IDS[3],
            labels.stop_bits.clone(),
            index_of(&STOP_BIT_OPTIONS, params.stop_bits),
        ),
        |row, bits| {
            let bits = *bits;
            row.choice(bits.to_string(), pick(FrameField::StopBits(bits)))
        },
    );

    let flows = [
        SerialFlowControl::None,
        SerialFlowControl::RtsCts,
        SerialFlowControl::XonXoff,
    ]
    .into_iter()
    .fold(
        OptionRow::new(
            FRAME_IDS[4],
            labels.flow_control.clone(),
            Profile::flow_index(params.flow_control),
        ),
        |row, flow| {
            row.choice(
                Profile::flow_label(flow, locale == "en").to_owned(),
                pick(FrameField::FlowControl(flow)),
            )
        },
    );
    vec![
        bauds.render(tokens),
        widths.render(tokens),
        parities.render(tokens),
        stops.render(tokens),
        flows.render(tokens),
    ]
}

/// One selectable frame field, carried by the option buttons' click handlers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameField {
    BaudRate(u32),
    DataBits(u8),
    Parity(Parity),
    StopBits(u8),
    FlowControl(SerialFlowControl),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_accessibility_ids_do_not_collide_with_other_rows_or_choices() {
        let mut ids = std::collections::HashSet::new();
        for (id, count) in FRAME_IDS.into_iter().zip([
            BAUD_RATES.len(),
            DATA_BIT_OPTIONS.len(),
            PARITY_OPTIONS.len(),
            STOP_BIT_OPTIONS.len(),
            3,
        ]) {
            assert!(ids.insert(id.to_owned()));
            for i in 0..count {
                assert!(ids.insert(format!("{id}-{i}")));
            }
        }
    }

    #[test]
    fn frame_fields_carry_their_own_value() {
        assert_eq!(FrameField::BaudRate(115_200), FrameField::BaudRate(115_200));
        assert_ne!(FrameField::DataBits(8), FrameField::DataBits(7));
        assert_eq!(
            FrameField::Parity(Parity::Even),
            FrameField::Parity(Parity::Even)
        );
        assert_ne!(FrameField::StopBits(1), FrameField::StopBits(2));
    }

    #[test]
    fn option_rows_count_the_documented_choices() {
        assert_eq!(BAUD_RATES.len(), 11);
        assert_eq!(DATA_BIT_OPTIONS.len(), 4);
        assert_eq!(PARITY_OPTIONS.len(), 3);
        assert_eq!(STOP_BIT_OPTIONS.len(), 2);
    }
}
