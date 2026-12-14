//! The legacy v1 catalog supplies hues only. Do not infer or apply a mode from a tint.
#[cfg(test)]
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
    #[serde(deserialize_with = "rgb_or_null")]
    background: Option<u32>,
}

const BUNDLE: &str = include_str!("../../../../../assets/themes/appearance-presets.v1.json");
const IDS: [&str; 9] = [
    "light",
    "dark",
    "slate",
    "azure",
    "jade",
    "violet",
    "amber",
    "custom",
    "high-contrast",
];

fn rgb_or_null<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    use serde::Deserialize;
    Option::<String>::deserialize(d)?
        .map(|s| {
            s.strip_prefix('#')
                .filter(|digits| digits.len() == 6 && digits.bytes().all(|c| c.is_ascii_hexdigit()))
                .and_then(|digits| u32::from_str_radix(digits, 16).ok())
                .ok_or_else(|| serde::de::Error::custom("background must be #RRGGBB or null"))
        })
        .transpose()
}

#[derive(Debug, PartialEq)]
enum Invalid {
    Json(String),
    Version(u8),
    Unknown(String),
    Duplicate(String),
    Missing(&'static str),
    Field(String, &'static str),
}

fn parse(source: &str) -> Result<Vec<Recipe>, Invalid> {
    let catalog: Catalog =
        serde_json::from_str(source).map_err(|e| Invalid::Json(e.to_string()))?;
    if catalog.version != 1 {
        return Err(Invalid::Version(catalog.version));
    }
    let mut seen = std::collections::HashSet::new();
    for r in &catalog.presets {
        // The closed v1 vocabulary also rejects case aliases and malformed IDs.
        if !IDS.contains(&r.id.as_str()) {
            return Err(Invalid::Unknown(r.id.clone()));
        }
        if !seen.insert(r.id.as_str()) {
            return Err(Invalid::Duplicate(r.id.clone()));
        }
        for (field, label) in [("zh", &r.zh), ("en", &r.en)] {
            if label.trim().is_empty() || label.chars().any(|c| c.is_ascii_control()) {
                return Err(Invalid::Field(r.id.clone(), field));
            }
        }
        if r.mode >= 3 {
            return Err(Invalid::Field(r.id.clone(), "mode"));
        }
        if r.swatch >= super::visual::COLORS.len() {
            return Err(Invalid::Field(r.id.clone(), "swatch"));
        }
    }
    for id in IDS {
        if !seen.contains(id) {
            return Err(Invalid::Missing(id));
        }
    }
    Ok(catalog.presets)
}

pub(super) fn all() -> &'static [Recipe] {
    static BUILTINS: OnceLock<Vec<Recipe>> = OnceLock::new();
    // Recipes are optional shortcuts. Keep the current theme and manual controls
    // intact rather than staging a partially validated catalog.
    BUILTINS.get_or_init(|| {
        parse(BUNDLE).unwrap_or_else(|err| {
            eprintln!("Janus: disabled invalid bundled appearance presets: {err:?}");
            Vec::new()
        })
    })
}

// Reuse only the color of a bundled recipe, never its mode, accent
// selection, contrast preference, or previously saved custom RGB.
pub(super) fn tint_rgb(id: &str, fallback: u32) -> u32 {
    all()
        .iter()
        .find(|r| r.id == id)
        .and_then(|r| r.background)
        .unwrap_or(fallback)
}

#[cfg(test)]
impl Recipe {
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
        v.custom_background = self.background;
        v.tint = None;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Appearance, Tokens};
    use super::*;
    fn invalid(change: impl FnOnce(&mut serde_json::Value)) -> Invalid {
        let mut doc: serde_json::Value = serde_json::from_str(BUNDLE).unwrap();
        change(&mut doc);
        parse(&doc.to_string())
            .err()
            .expect("invalid bundle accepted")
    }

    #[test]
    fn schema_matches_closed_catalog() {
        let schema: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../assets/themes/appearance-presets.v1.schema.json"
        ))
        .unwrap();
        let list = &schema["properties"]["presets"];
        assert_eq!(
            list["items"]["properties"]["id"]["enum"],
            serde_json::json!(IDS)
        );
        assert_eq!(
            list["items"]["properties"]["swatch"]["maximum"],
            super::super::visual::COLORS.len() - 1
        );
        assert_eq!(list["maxItems"], IDS.len());
        assert_eq!(list["allOf"].as_array().unwrap().len(), IDS.len());
        for (i, id) in IDS.iter().enumerate() {
            assert_eq!(
                list["allOf"][i]["contains"]["properties"]["id"]["const"],
                *id
            );
        }
    }

    #[test]
    fn rejects_invalid_catalogs_before_staging() {
        use serde_json::json;
        assert!(parse("{").is_err());
        assert_eq!(invalid(|d| d["version"] = json!(2)), Invalid::Version(2));
        assert!(matches!(
            invalid(|d| d["extra"] = json!(true)),
            Invalid::Json(_)
        ));
        assert!(matches!(
            invalid(|d| {
                d["presets"].as_array_mut().unwrap().pop();
            }),
            Invalid::Missing(_)
        ));
        assert!(matches!(
            invalid(|d| d["presets"][1]["id"] = d["presets"][0]["id"].clone()),
            Invalid::Duplicate(_)
        ));
        for id in ["new-id", "Dark", " dark", ""] {
            assert_eq!(
                invalid(|d| d["presets"][0]["id"] = json!(id)),
                Invalid::Unknown(id.into())
            );
        }
        for (field, value) in [
            ("mode", json!(3)),
            ("swatch", json!(10)),
            ("zh", json!("  ")),
            ("en", json!("a\nb")),
        ] {
            assert!(
                matches!(invalid(|d|d["presets"][0][field]=value),Invalid::Field(_,f) if f==field)
            );
        }
        for value in [
            "#ABC",
            "##000000",
            "112233",
            "#+12345",
            "#gggggg",
            "#12345678",
        ] {
            assert!(matches!(
                invalid(|d| d["presets"][0]["background"] = json!(value)),
                Invalid::Json(_)
            ));
        }
        for key in ["background", "zh", "en", "swatch", "mode", "id"] {
            assert!(matches!(
                invalid(|d| {
                    d["presets"][0].as_object_mut().unwrap().remove(key);
                }),
                Invalid::Json(_)
            ));
        }
        assert!(matches!(
            invalid(|d| d["presets"][0]["extra"] = json!(0)),
            Invalid::Json(_)
        ));
    }

    #[test]
    fn recipes_are_valid_distinct_and_survive_v1_roundtrip() {
        let mut ids = std::collections::HashSet::new();
        let mut results = std::collections::HashSet::new();
        for r in all() {
            assert!(ids.insert(&r.id));
            assert!(!r.en.is_empty() && !r.zh.is_empty());
            let mut v = Values {
                english: true,
                ..Default::default()
            };
            r.stage(&mut v);
            assert!(v.english);
            assert!(v.validate(Appearance).is_ok());
            let loaded: Values = serde_json::from_str(&serde_json::to_string(&v).unwrap()).unwrap();
            assert_eq!(v, loaded);
            let t = loaded.appearance_tokens(Tokens::for_theme(loaded.theme_mode()));
            let shell = loaded.tinted_shell(t);
            assert_eq!(
                t.background,
                Tokens::for_theme(loaded.theme_mode()).background
            );
            assert_eq!(v.custom_background, r.background);
            assert!(
                results.insert((t.accent, shell.background, t.line)),
                "{}",
                r.id
            );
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
