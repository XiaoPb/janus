//! Offline, platform-specific inventory stamped by build.rs.
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Deserialize)]
pub(super) struct Library {
    pub name: String,
    pub version: Option<String>,
    pub license: String,
    pub declared: String,
    documents: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct Catalog {
    libraries: Vec<Library>,
    texts: HashMap<String, String>,
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!(concat!(env!("OUT_DIR"), "/third-party.json")))
            .expect("third-party catalog checked at build time")
    })
}

pub(super) fn libraries() -> &'static [Library] {
    &catalog().libraries
}

impl Library {
    pub(super) fn documents(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.documents.iter().map(|(title, key)| {
            (
                title.as_str(),
                catalog()
                    .texts
                    .get(key)
                    .expect("document in catalog")
                    .as_str(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn embedded_inventory_has_current_versions_and_complete_documents() {
        let entries = libraries();
        // All release targets contain more than a few hundred resolved dependencies.
        assert!(entries.len() > 250);
        let mut unique = HashSet::new();
        for row in entries {
            assert!(unique.insert((&row.name, &row.version)));
            assert!(!row.license.is_empty());
            assert!(!row.license.contains(" OR "), "{}", row.name);
            assert!(!row.declared.is_empty());
            assert!(row.documents().all(|(_, text)| !text.trim().is_empty()));
            assert!(row.documents().count() > 0);
        }
        for expected in ["gpui-kit", "gpui", "tokio", "Tabler Icons", "Lucide icon"] {
            assert!(entries.iter().any(|row| row.name == expected), "{expected}");
        }
        let adler = entries.iter().find(|row| row.name == "adler2").unwrap();
        assert_eq!(adler.license, "MIT");
        assert!(adler.declared.contains(" OR "));
        assert_eq!(
            adler.documents().next().map(|(title, _)| title),
            Some("LICENSE-MIT")
        );
        assert!(adler.documents().any(|(title, _)| title == "LICENSE-0BSD"));
        let ring = entries.iter().find(|row| row.name == "ring").unwrap();
        assert_eq!(ring.license, "Apache-2.0 AND ISC");
        let tabler = entries
            .iter()
            .find(|row| row.name == "Tabler Icons")
            .unwrap();
        assert!(tabler.documents().any(|(name, _)| name == "NOTICE.md"));
        assert_eq!(
            entries.iter().any(|row| row.name == "Lua"),
            env!("JANUS_WITH_LUA_BUILD") == "true"
        );
    }
}
