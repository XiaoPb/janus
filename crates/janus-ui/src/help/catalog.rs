use std::{collections::HashSet, sync::OnceLock};

use serde::Deserialize;

const INDEX: &str = include_str!("../../../../docs/help/index.json");

fn source(path: &str) -> Option<&'static str> {
    macro_rules! bundled {
        ($($file:literal),+ $(,)?) => {
            match path {
                $($file => Some(include_str!(concat!("../../../../docs/", $file))),)+
                _ => None,
            }
        }
    }
    bundled!(
        "help/README.md",
        "help/en.md",
        "guides/lua/zh-CN/README.md",
        "guides/lua/zh-CN/api.md",
        "guides/lua/en/README.md",
        "guides/lua/en/api.md"
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Destination {
    pub page: String,
    pub anchor: Option<String>,
}

impl Destination {
    pub fn page(page: &str) -> Self {
        Self {
            page: page.into(),
            anchor: None,
        }
    }
}

#[derive(Deserialize)]
pub(super) struct Words {
    #[serde(rename = "zh-CN")]
    zh: String,
    en: String,
}

impl Words {
    pub fn get(&self, en: bool) -> &str {
        if en { &self.en } else { &self.zh }
    }
}

#[derive(Deserialize)]
pub(super) struct Anchor {
    pub id: String,
    pub headings: Words,
}

#[derive(Deserialize)]
pub(super) struct Page {
    pub id: String,
    pub titles: Words,
    #[serde(flatten)]
    paths: Words,
    #[serde(default)]
    pub anchors: Vec<Anchor>,
}

impl Page {
    pub fn text(&self, en: bool) -> &'static str {
        source(self.paths.get(en)).unwrap_or_default()
    }
    pub fn heading(&self, id: &str, en: bool) -> Option<&str> {
        self.anchors
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.headings.get(en))
    }
}

#[derive(Deserialize)]
pub(super) struct Module {
    pub id: String,
    pub titles: Words,
    #[serde(default)]
    pub sections: Vec<Page>,
    #[serde(default)]
    pub modules: Vec<Module>,
}

#[derive(Deserialize)]
pub(super) struct Catalog {
    schema_version: u32,
    pub home: Page,
    pub modules: Vec<Module>,
}

pub(super) fn catalog() -> Option<&'static Catalog> {
    static CATALOG: OnceLock<Option<Catalog>> = OnceLock::new();
    CATALOG.get_or_init(|| Catalog::parse(INDEX)).as_ref()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
}

fn prefer<'a>(
    old: Option<(u8, Option<&'a str>)>,
    next: (u8, Option<&'a str>),
) -> Option<(u8, Option<&'a str>)> {
    if old.is_none_or(|(score, anchor)| {
        next.0 < score || (next.0 == score && anchor.is_none() && next.1.is_some())
    }) {
        Some(next)
    } else {
        old
    }
}

fn valid_modules<'a>(modules: &'a [Module], depth: usize, ids: &mut HashSet<&'a str>) -> bool {
    const MAX_MODULE_DEPTH: usize = 8;
    modules.iter().all(|m| {
        depth <= MAX_MODULE_DEPTH
            && valid_id(&m.id)
            && ids.insert(&m.id)
            && (!m.sections.is_empty() || !m.modules.is_empty())
            && [false, true]
                .into_iter()
                .all(|en| !m.titles.get(en).trim().is_empty())
            && valid_modules(&m.modules, depth + 1, ids)
    })
}
impl Catalog {
    fn parse(json: &str) -> Option<Self> {
        let this: Self = serde_json::from_str(json).ok()?;
        if this.schema_version != 1 || this.home.id != "home" {
            return None;
        }
        let mut ids = HashSet::new();
        let mut paths = HashSet::new();
        if !valid_modules(&this.modules, 1, &mut ids) {
            return None;
        }
        for p in this.pages() {
            if !valid_id(&p.id) || !ids.insert(&p.id) {
                return None;
            }
            let mut anchors = HashSet::new();
            if p.anchors
                .iter()
                .any(|a| !valid_id(&a.id) || !anchors.insert(&a.id))
            {
                return None;
            }
            for en in [false, true] {
                let path = p.paths.get(en);
                let md = source(path)?;
                if !paths.insert(path) || p.titles.get(en).trim().is_empty() || md.trim().is_empty()
                {
                    return None;
                }
                // Network and external media are not a feature of the embedded help.
                if md.contains("![") || md.contains("<img") || md.contains("<iframe") {
                    return None;
                }
                for anchor in &p.anchors {
                    let h = anchor.headings.get(en);
                    if h.is_empty()
                        || md
                            .lines()
                            .filter(|line| {
                                line.starts_with('#')
                                    && line.trim_start_matches('#').strip_prefix(' ') == Some(h)
                            })
                            .count()
                            != 1
                    {
                        return None;
                    }
                }
            }
        }
        Some(this)
    }

    pub fn pages(&self) -> impl Iterator<Item = &Page> {
        fn visit<'a>(modules: &'a [Module], output: &mut Vec<&'a Page>) {
            for module in modules {
                output.extend(&module.sections);
                visit(&module.modules, output);
            }
        }
        let mut output = vec![&self.home];
        visit(&self.modules, &mut output);
        output.into_iter()
    }
    pub fn page(&self, id: &str) -> Option<&Page> {
        self.pages().find(|p| p.id == id)
    }

    pub fn results(&self, query: &str, en: bool) -> Vec<Destination> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut hits = self
            .pages()
            .filter_map(|p| {
                let mut best = None;
                for lang in [en, !en] {
                    let title = p.titles.get(lang).to_lowercase();
                    if title == q || p.id == q {
                        best = prefer(best, (0, None));
                    } else if title.starts_with(&q) {
                        best = prefer(best, (2, None));
                    } else if title.contains(&q) {
                        best = prefer(best, (3, None));
                    }
                    let mut section = None;
                    let mut fenced = false;
                    for line in p.text(lang).lines() {
                        if line.trim_start().starts_with("```") {
                            fenced = !fenced;
                        }
                        if !fenced
                            && line.starts_with('#')
                            && let Some(heading) = line.trim_start_matches('#').strip_prefix(' ')
                        {
                            section = p.anchors.iter().find(|a| a.headings.get(lang) == heading);
                        }
                        let lower = line.to_lowercase();
                        if !lower.contains(&q) {
                            continue;
                        }
                        let id = section.map(|a| a.id.as_str());
                        let exact_api = (q.contains('.') || q.contains(':'))
                            && lower
                                .split(|c: char| {
                                    !c.is_ascii_alphanumeric() && !matches!(c, '_' | ':' | '.')
                                })
                                .any(|part| part == q);
                        let score = if exact_api {
                            1
                        } else if section
                            .is_some_and(|a| a.headings.get(lang).to_lowercase().contains(&q))
                        {
                            3
                        } else if id.is_some() {
                            4
                        } else {
                            5
                        };
                        best = prefer(best, (score, id));
                    }
                }
                best.map(|(score, anchor)| {
                    (
                        score,
                        Destination {
                            page: p.id.clone(),
                            anchor: anchor.map(str::to_owned),
                        },
                    )
                })
            })
            .collect::<Vec<_>>();
        hits.sort_by_key(|(score, _)| *score);
        hits.into_iter().map(|(_, dest)| dest).collect()
    }

    pub fn link(&self, current: &Page, en: bool, url: &str) -> Option<(Destination, bool)> {
        if url.is_empty()
            || url.starts_with('/')
            || url
                .bytes()
                .any(|c| c.is_ascii_control() || matches!(c, b':' | b'\\' | b'?' | b'%'))
        {
            return None;
        }
        let (relative, fragment) = url
            .split_once('#')
            .map_or((url, None), |(r, f)| (r, Some(f)));
        let (page, lang) = if relative.is_empty() {
            (current, en)
        } else {
            let (parent, _) = current.paths.get(en).rsplit_once('/')?;
            let mut parts = parent.split('/').collect::<Vec<_>>();
            for segment in relative.split('/') {
                match segment {
                    "" => return None,
                    "." => {}
                    ".." => {
                        parts.pop()?;
                    }
                    name => parts.push(name),
                }
            }
            let path = parts.join("/");
            self.pages().find_map(|p| {
                [false, true]
                    .into_iter()
                    .find(|&lang| p.paths.get(lang) == path)
                    .map(|lang| (p, lang))
            })?
        };
        let anchor = match fragment {
            None => None,
            Some(id) => Some(page.anchors.iter().find(|a| a.id == id)?.id.clone()),
        };
        Some((
            Destination {
                page: page.id.clone(),
                anchor,
            },
            lang,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accepts_legacy_flat_and_recursive_catalogs_without_changing_page_keys() {
        let mut json: serde_json::Value = serde_json::from_str(INDEX).unwrap();
        let module = json["modules"][0].as_object_mut().unwrap();
        let mut lua = module
            .remove("modules")
            .unwrap()
            .as_array_mut()
            .unwrap()
            .remove(0);
        let sections = lua.as_object_mut().unwrap().remove("sections").unwrap();
        module.insert("sections".into(), sections.clone());
        let flat = Catalog::parse(&json.to_string()).unwrap();
        assert!(flat.page("lua.api").is_some());

        let mut three = json.clone();
        let module = three["modules"][0].as_object_mut().unwrap();
        module.remove("sections");
        lua["modules"] = serde_json::json!([{
            "id":"lua.scripting", "titles":{"zh-CN":"脚本","en":"Scripting"}, "sections":sections
        }]);
        module.insert("modules".into(), serde_json::json!([lua]));
        let nested = Catalog::parse(&three.to_string()).unwrap();
        assert_eq!(nested.modules[0].modules[0].modules[0].id, "lua.scripting");
        assert_eq!(nested.pages().count(), 3);
        let api = nested.page("lua.api").unwrap();
        assert_eq!(
            nested.link(api, true, "README.md"),
            Some((Destination::page("lua.guide"), true))
        );
        let mut duplicate = three.clone();
        duplicate["modules"][0]["modules"][0]["modules"][0]["id"] = "lua.api".into();
        assert!(Catalog::parse(&duplicate.to_string()).is_none());
        let mut empty = three;
        empty["modules"][0]["modules"][0]["modules"][0]
            .as_object_mut()
            .unwrap()
            .remove("sections");
        assert!(Catalog::parse(&empty.to_string()).is_none());
    }

    #[test]
    fn bilingual_help_catalog_registers_compile_time_sources() {
        let c = catalog().unwrap();
        assert_eq!(c.pages().count(), 3);
        let reference = c.page("lua.api").unwrap();
        for en in [false, true] {
            assert!(reference.text(en).contains("dev:subscribe"));
            assert!(reference.heading("protocols", en).is_some());
            assert_eq!(
                c.results("dev:subscribe", en)[0],
                Destination {
                    page: "lua.api".into(),
                    anchor: Some("transports".into())
                }
            );
        }
        for invalid in [
            INDEX.replacen("\"schema_version\": 1", "\"schema_version\": 2", 1),
            INDEX.replace("help/en.md", "help/not-bundled.md"),
            INDEX.replace("\"id\": \"lua.api\"", "\"id\": \"lua.guide\""),
            INDEX.replace("\"Protocols\"", "\"does-not-exist\""),
        ] {
            assert!(Catalog::parse(&invalid).is_none());
        }
    }

    #[test]
    fn help_links_cannot_launch_repository_files_or_external_targets() {
        let book = catalog().unwrap();
        assert_eq!(
            book.link(&book.home, false, "en.md"),
            Some((Destination::page("home"), true))
        );
        assert_eq!(
            book.link(&book.home, true, "README.md"),
            Some((Destination::page("home"), false))
        );
        let reference = book.page("lua.api").unwrap();
        assert_eq!(
            book.link(reference, false, "../en/api.md"),
            Some((Destination::page("lua.api"), true))
        );
        let c = catalog().unwrap();
        let source = c.page("lua.api").unwrap();
        assert_eq!(
            c.link(source, true, "README.md"),
            Some((Destination::page("lua.guide"), true))
        );
        assert_eq!(
            c.link(source, true, "../zh-CN/api.md#protocols"),
            Some((
                Destination {
                    page: "lua.api".to_owned(),
                    anchor: Some("protocols".to_owned()),
                },
                false
            ))
        );
        for link in [
            "https://example.com",
            "//example.com",
            "file:///docs/help/en.md",
            "../../../README.md",
            "../../../../docs/help/en.md",
            "api.md#missing",
            "%2e%2e/en/api.md",
            "api.md?next=x",
            "../en\\api.md",
        ] {
            assert!(c.link(source, true, link).is_none(), "{link}");
        }
    }
}
