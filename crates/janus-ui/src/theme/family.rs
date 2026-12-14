//! Portable theme resources. Parsing never activates a theme or accesses the filesystem.
//! Contrast must be checked again after resolving tokens and user overrides (TH-02).
use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Deserializer, Serialize};

use super::Material;

pub const MAX_BYTES: usize = 64 * 1024;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Family {
    schema_version: u32,
    pub id: String,
    pub label: Label,
    pub material: String,
    pub variants: Variants,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    #[serde(rename = "zh-CN")]
    pub zh_cn: String,
    pub en: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Variants {
    pub light: Variant,
    pub dark: Variant,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    pub base: String,
    pub accent: String,
    pub background: String,
    #[serde(default)]
    pub colors: Colors,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub chart: Option<[String; 8]>,
}

// Omitted overrides inherit from the base. Explicit null is not an override.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(de: D) -> Result<Option<T>, D::Error> {
    T::deserialize(de).map(Some)
}

macro_rules! semantic_colors {
    ($($key:ident => $name:literal),+ $(,)?) => {
        #[derive(Debug, Default, Deserialize, Serialize)]
        #[serde(deny_unknown_fields)]
        pub struct Colors {
            $(#[serde(rename=$name, default, deserialize_with="present", skip_serializing_if="Option::is_none")]
            pub $key: Option<String>,)+
        }
        impl Colors {
            fn check(&self,path:&str)->Result<()> {
                $(if let Some(value)=&self.$key {
                    check_rgb(value,&format!("{path}.colors.{}",$name))?;
                })+
                Ok(())
            }
        }
    }
}
semantic_colors! {
    surface=>"surface", text=>"text", secondary=>"secondary", border=>"border",
    accent_foreground=>"accentForeground", accent_hover=>"accentHover",
    accent_pressed=>"accentPressed", selection=>"selection", focus=>"focus",
    success=>"success", warning=>"warning", error=>"error",
}

fn check_rgb(value: &str, path: &str) -> Result<()> {
    ensure!(
        value.len() == 7
            && value.starts_with('#')
            && value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit),
        "{path}: expected #RRGGBB"
    );
    Ok(())
}

impl Family {
    pub fn material_kind(&self) -> Result<Material> {
        Ok(match self.material.as_str() {
            "solid" => Material::Solid,
            "mica" => Material::Mica,
            "mica_alt" => Material::MicaAlt,
            "acrylic" => Material::Acrylic,
            "glass" => Material::Glass,
            "transparent" => Material::Transparent,
            _ => anyhow::bail!("material: unknown material"),
        })
    }
}

pub fn parse(bytes: &[u8]) -> Result<Family> {
    ensure!(bytes.len() <= MAX_BYTES, "theme exceeds 64 KiB");
    // Deserialize the original input directly so duplicate fields cannot be silently overwritten.
    let family: Family = serde_json::from_slice(bytes)?;
    // Serde structs also accept positional arrays. Only chart is allowed to be an array.
    let raw: serde_json::Value = serde_json::from_slice(bytes)?;
    for pointer in [
        "",
        "/label",
        "/variants",
        "/variants/light",
        "/variants/dark",
        "/variants/light/colors",
        "/variants/dark/colors",
    ] {
        if let Some(node) = raw.pointer(pointer) {
            ensure!(node.is_object(), "{pointer}: expected object");
        }
    }
    ensure!(family.schema_version == 1, "schemaVersion: expected 1");
    let id = family.id.as_bytes();
    ensure!(
        (1..=48).contains(&id.len())
            && id[0].is_ascii_lowercase()
            && id
                .iter()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-'),
        "id: invalid theme identifier"
    );
    for (key, text) in [("zh-CN", &family.label.zh_cn), ("en", &family.label.en)] {
        ensure!(
            !text.trim().is_empty()
                && text.chars().count() <= 64
                && !text.chars().any(char::is_control),
            "label.{key}: invalid label"
        );
    }
    family.material_kind()?;
    for (path, variant, base) in [
        ("variants.light", &family.variants.light, "snow"),
        ("variants.dark", &family.variants.dark, "ink"),
    ] {
        ensure!(variant.base == base, "{path}.base: expected {base}");
        check_rgb(&variant.accent, &format!("{path}.accent"))?;
        check_rgb(&variant.background, &format!("{path}.background"))?;
        variant.colors.check(path)?;
        if let Some(chart) = &variant.chart {
            for (i, color) in chart.iter().enumerate() {
                check_rgb(color, &format!("{path}.chart[{i}]"))?;
            }
        }
    }
    Ok(family)
}

pub fn catalog<'a>(
    sources: impl IntoIterator<Item = &'a [u8]>,
) -> Result<BTreeMap<String, Family>> {
    let mut entries = BTreeMap::new();
    for (index, bytes) in sources.into_iter().enumerate() {
        let family = parse(bytes).with_context(|| format!("theme[{index}]"))?;
        ensure!(
            !entries.contains_key(&family.id),
            "theme[{index}].id: duplicate {}",
            family.id
        );
        entries.insert(family.id.clone(), family);
    }
    Ok(entries)
}

macro_rules! builtin {
    ($name:literal) => {
        include_bytes!(concat!(
            "../../../../assets/themes/families/",
            $name,
            ".json"
        ))
        .as_slice()
    };
}
pub fn builtins() -> Result<BTreeMap<String, Family>> {
    catalog([
        builtin!("janus"),
        builtin!("slate"),
        builtin!("azure"),
        builtin!("jade"),
        builtin!("violet"),
        builtin!("amber"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    const SAMPLE: &str = include_str!("../../../../assets/themes/families/azure.json");

    #[test]
    fn complete_pairs_round_trip() {
        let all = builtins().unwrap();
        assert_eq!(
            all.keys().map(String::as_str).collect::<Vec<_>>(),
            ["amber", "azure", "jade", "janus", "slate", "violet"]
        );
        for family in all.values() {
            let encoded = serde_json::to_vec(family).unwrap();
            assert_eq!(parse(&encoded).unwrap().id, family.id);
        }
        assert_eq!(all["janus"].material_kind().unwrap(), Material::MicaAlt);
    }

    #[test]
    fn rejects_collisions_and_duplicate_fields() {
        assert!(catalog([SAMPLE.as_bytes(), SAMPLE.as_bytes()]).is_err());
        for key in ["id", "accent", "en"] {
            let bad = SAMPLE.replacen(
                &format!(r#""{key}":"#),
                &format!(r#""{key}":"bad","{key}":"#),
                1,
            );
            assert!(
                parse(bad.as_bytes())
                    .unwrap_err()
                    .to_string()
                    .contains("duplicate field")
            );
        }
    }

    #[test]
    fn limits_bytes_and_encoding() {
        let mut bytes = SAMPLE.as_bytes().to_vec();
        bytes.resize(MAX_BYTES, b' ');
        parse(&bytes).unwrap();
        bytes.push(b' ');
        assert!(parse(&bytes).is_err());
        assert!(parse(&[255]).is_err());
    }

    #[test]
    fn rejects_wrong_structure_and_unsafe_resources() {
        let mut sample: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        for (key, value) in [
            ("schemaVersion", "2"),
            ("id", r#""../a""#),
            ("material", r#""other""#),
            ("label", r#"["zh","en"]"#),
            ("variants", r#"{}"#),
        ] {
            let mut bad = sample.clone();
            bad[key] = serde_json::from_str(value).unwrap();
            assert!(parse(&serde_json::to_vec(&bad).unwrap()).is_err());
        }
        for base in ["ink", "https://example.org", "../snow", "script:run"] {
            assert!(parse(SAMPLE.replace("snow", base).as_bytes()).is_err());
        }
        sample["variants"].as_object_mut().unwrap().remove("dark");
        assert!(parse(&serde_json::to_vec(&sample).unwrap()).is_err());
    }

    #[test]
    fn strict_semantics_and_palette() {
        use serde_json::json;
        let mut value: serde_json::Value = serde_json::from_str(SAMPLE).unwrap();
        let light = &mut value["variants"]["light"];
        light["colors"] = json!({"accentHover":"#AabBcC"});
        light["chart"] = json!(vec!["#112233"; 8]);
        parse(&serde_json::to_vec(&value).unwrap()).unwrap();
        for (key, bad) in [
            ("colors", json!({"text":null})),
            ("colors", json!({"accent":"#123456"})),
            ("colors", json!({"script":"run"})),
            ("colors", json!({"text":"#FF000080"})),
            ("chart", json!(vec!["#123456"; 7])),
            ("chart", json!(vec!["#123456"; 9])),
            ("chart", json!(vec!["#xxxxxx"; 8])),
            ("accent", json!("123456")),
            ("background", json!("#FFF")),
            ("accent", json!("#FFFF00FF")),
        ] {
            let mut copy = value.clone();
            copy["variants"]["light"][key] = bad;
            assert!(parse(&serde_json::to_vec(&copy).unwrap()).is_err());
        }
    }
}
