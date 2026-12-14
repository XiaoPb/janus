//! Bundled recipes expand into explicit v1 fields; never infer identity from saved colors.
use super::Values;
use std::sync::OnceLock;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    presets: Vec<Recipe>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Recipe {
    id: String,
    zh: String,
    en: String,
    mode: usize,
    swatch: usize,
    background: Option<String>,
}

pub(super) fn all() -> &'static [Recipe] {
    static BUILTINS: OnceLock<Vec<Recipe>> = OnceLock::new();
    BUILTINS.get_or_init(|| {
        let catalog: Catalog = serde_json::from_str(include_str!(
            "../../../../../assets/themes/appearance-presets.v1.json"
        ))
        .expect("invalid bundled appearance recipes");
        assert_eq!(catalog.version, 1);
        catalog.presets
    })
}

impl Recipe {
    pub(super) fn label(&self, en: bool) -> &str {
        if en { &self.en } else { &self.zh }
    }
    pub(super) fn stage(&self, v: &mut Values) {
        if self.id == "custom" {
            v.custom_accent = Some(v.accent_rgb());
            v.contrast = false;
            return;
        }
        v.theme = self.mode;
        v.custom_accent = None;
        v.accent = self.swatch;
        v.contrast = self.id == "high-contrast";
        v.custom_background = self.background.as_deref().map(|hex| {
            u32::from_str_radix(hex.trim_start_matches('#'), 16).expect("invalid bundled color")
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Appearance, Tokens};
    use super::*;
    #[test]
    fn recipes_are_valid_distinct_and_survive_v1_roundtrip() {
        let mut ids = std::collections::HashSet::new();
        let mut results = std::collections::HashSet::new();
        for r in all() {
            assert!(ids.insert(&r.id));
            assert!(!r.en.is_empty() && !r.zh.is_empty());
            let mut v = Values::default();
            v.english = true;
            r.stage(&mut v);
            assert!(v.english);
            assert!(v.validate(Appearance).is_ok());
            let loaded: Values = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
            assert_eq!(v, loaded);
            let t = loaded.appearance_tokens(Tokens::for_theme(loaded.theme_mode()));
            if let Some(bg) = v.custom_background {
                assert_eq!(t.background, bg, "{}", r.id);
            }
            assert!(results.insert((t.accent, t.background, t.line)), "{}", r.id);
            let floor = if v.contrast { 7. } else { 4.5 };
            for ink in [t.ink, t.ink_muted, t.accent] {
                assert!(
                    crate::ui::contrast(ink, t.background) >= floor,
                    "{} #{ink:06x}",
                    r.id
                );
            }
        }
        assert_eq!(ids.len(), 9);
    }
}
