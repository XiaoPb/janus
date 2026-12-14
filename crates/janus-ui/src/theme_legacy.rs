use std::rc::Rc;

use gpui_kit::{
    App,
    component::theme::{Theme, ThemeConfig},
};
use janus_services::ThemeMode as JanusThemeMode;

const LIGHT: &str = include_str!("../../../assets/themes/janus-light.json");
const DARK: &str = include_str!("../../../assets/themes/janus-dark.json");

pub fn init(cx: &mut App) {
    apply(cx, JanusThemeMode::Light);
}

pub fn apply(cx: &mut App, mode: JanusThemeMode) {
    let json = match mode {
        JanusThemeMode::Dark => DARK,
        JanusThemeMode::System | JanusThemeMode::Light => LIGHT,
    };
    let config: ThemeConfig = serde_json::from_str(json).expect("invalid bundled Janus theme");
    Theme::update(cx, |theme| theme.apply_config(&Rc::new(config)));
}
