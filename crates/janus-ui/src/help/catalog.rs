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
        "guides/lua/en/api.md",
        "help/modules/automation.en.md",
        "help/modules/automation.md",
        "help/modules/ble.en.md",
        "help/modules/ble.md",
        "help/modules/dashboard.en.md",
        "help/modules/dashboard.md",
        "help/modules/factory.en.md",
        "help/modules/factory.md",
        "help/modules/mcp-tools.en.md",
        "help/modules/mcp-tools.md",
        "help/modules/mqtt.en.md",
        "help/modules/mqtt.md",
        "help/modules/ota.en.md",
        "help/modules/ota.md",
        "help/modules/plot.en.md",
        "help/modules/plot.md",
        "help/modules/protocol-tests.en.md",
        "help/modules/protocol-tests.md",
        "help/modules/protocols.en.md",
        "help/modules/protocols.md",
        "help/modules/rfc2217.en.md",
        "help/modules/rfc2217.md",
        "help/modules/rtt.en.md",
        "help/modules/rtt.md",
        "help/modules/settings.en.md",
        "help/modules/settings.md",
        "help/modules/tcp.en.md",
        "help/modules/tcp.md",
        "help/modules/tools.en.md",
        "help/modules/tools.md",
        "help/modules/uart.en.md",
        "help/modules/uart.md",
        "help/modules/updates.en.md",
        "help/modules/updates.md",
        "help/modules/workspace.en.md",
        "help/modules/workspace.md",
    )
}

// Help screenshots are compiled in by ID; the Markdown renderer never loads an image URL.
use gpui_kit::{Image, ImageFormat};
use std::sync::Arc;

pub(super) struct ImageAsset {
    bytes: &'static [u8],
    width: f32,
    height: f32,
    decoded: OnceLock<Arc<Image>>,
}
impl ImageAsset {
    pub fn image(&self) -> Arc<Image> {
        self.decoded
            .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Jpeg, self.bytes.to_vec())))
            .clone()
    }

    pub fn height_for_width(&self, width: f32) -> f32 {
        width.min(self.width) * self.height / self.width
    }
}

fn image_asset(id: &str) -> Option<&'static ImageAsset> {
    macro_rules! embedded {
        ($(($id:literal, $w:literal, $h:literal)),+ $(,)?) => {
            match id {
                $($id => {
                    static ASSET: ImageAsset = ImageAsset {
                        bytes: include_bytes!(concat!("../../../../docs/help/images/", $id, ".jpg")),
                        width: $w,
                        height: $h,
                        decoded: OnceLock::new(),
                    };
                    Some(&ASSET)
                },)+
                _ => None,
            }
        };
    }
    embedded!(
        ("automation", 2560., 1440.),
        ("automation-log", 2560., 1440.),
        ("automation-reply", 2560., 1440.),
        ("ble", 1027., 721.),
        ("dashboard-source", 2560., 1440.),
        ("dashboard-component", 2560., 1440.),
        ("dashboard-layout", 2560., 1440.),
        ("dashboard-invalid-held", 2560., 1440.),
        ("dashboard-invalid-partial", 2560., 1440.),
        ("dashboard-gauge-arc", 2560., 1440.),
        ("dashboard-gauge-linear", 2560., 1440.),
        ("dashboard-gallery-overview", 2560., 1440.),
        ("dashboard-gallery-analysis", 2560., 1440.),
        ("dashboard-gallery-motion", 2560., 1440.),
        ("dashboard-orientation-model", 2560., 1440.),
        ("dashboard-health-gh3036", 2560., 1440.),
        ("dashboard-health-gh3220", 2560., 1440.),
        ("dashboard-health-waveforms", 2560., 1440.),
        ("dashboard-health-tabs", 2560., 1440.),
        ("dashboard-gallery-data", 2560., 1440.),
        ("dashboard-table-paused-scroll", 2560., 1440.),
        ("dashboard-lamp-reopen", 2560., 1440.),
        ("dashboard-heatmap-filter", 2560., 1440.),
        ("native-frame-cobs", 2560., 1440.),
        ("native-frame-missing", 2560., 1440.),
        ("native-frame-slip", 2560., 1440.),
        ("factory", 2560., 1440.),
        ("help-reader", 1027., 673.),
        ("lua", 2560., 1440.),
        ("mcp", 1027., 721.),
        ("mqtt", 2560., 1440.),
        ("mqtt-connect", 2560., 1440.),
        ("mqtt-subscribe", 2560., 1440.),
        ("ota", 2560., 1440.),
        ("ota-goodix", 2560., 1440.),
        ("plot", 2560., 1440.),
        ("plot-analysis", 2560., 1440.),
        ("plot-csv-preview", 2560., 1440.),
        ("plot-import", 2560., 1440.),
        ("plot-source", 2560., 1440.),
        ("privacy", 2560., 1440.),
        ("protocols", 2560., 1440.),
        ("rfc2217", 2560., 1440.),
        ("settings", 2560., 1440.),
        ("settings-dark", 2560., 1440.),
        ("settings-opacity", 2560., 1440.),
        ("tcp", 2560., 1440.),
        ("tcp-connect", 2560., 1440.),
        ("tools", 2560., 1440.),
        ("tools-converter", 2560., 1440.),
        ("uart", 2560., 1440.),
        ("uart-connect", 2560., 1440.),
        ("uart-vt100", 2560., 1440.),
        ("updates", 2560., 1440.),
        ("workspace", 2560., 1440.),
    )
}

fn screenshot_prefix(doc_path: &str) -> Option<&'static str> {
    if doc_path.starts_with("help/modules/") {
        Some("../images/")
    } else if doc_path.starts_with("guides/lua/") {
        Some("../../../help/images/")
    } else {
        None
    }
}

#[derive(Deserialize)]
pub(super) struct Screenshot {
    id: String,
    pub alt: Words,
}

impl Screenshot {
    pub fn asset(&self) -> Option<&'static ImageAsset> {
        image_asset(&self.id)
    }

    fn markdown(&self, doc_path: &str, en: bool) -> Option<String> {
        let prefix = screenshot_prefix(doc_path)?;
        let alt = self.alt.get(en).trim();
        if self.asset().is_none() || alt.is_empty() || alt.contains(['[', ']', '\n', '\r']) {
            return None;
        }
        Some(format!("![{alt}]({prefix}{}.jpg)", self.id))
    }
}

fn screenshots_match(page: &Page, path: &str, en: bool, md: &str) -> bool {
    let expected = page
        .screenshots
        .iter()
        .map(|shot| shot.markdown(path, en))
        .collect::<Option<Vec<_>>>();
    let Some(expected) = expected else {
        return false;
    };
    let actual = md.lines().filter(|line| line.contains("!["));
    expected.iter().map(String::as_str).eq(actual)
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
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
}

impl Page {
    pub fn text(&self, en: bool) -> &'static str {
        source(self.paths.get(en)).unwrap_or_default()
    }
    pub fn reader_text(&self, en: bool) -> std::borrow::Cow<'static, str> {
        let md = self.text(en);
        if self.screenshots.is_empty() {
            std::borrow::Cow::Borrowed(md)
        } else {
            std::borrow::Cow::Owned(
                md.lines()
                    .filter(|line| !line.starts_with("!["))
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        }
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
            let mut image_ids = HashSet::new();
            if p.screenshots.iter().any(|shot| !image_ids.insert(&shot.id)) {
                return None;
            }
            for en in [false, true] {
                let path = p.paths.get(en);
                let md = source(path)?;
                if !paths.insert(path) || p.titles.get(en).trim().is_empty() || md.trim().is_empty()
                {
                    return None;
                }
                // Only explicit, bundled screenshots are eligible. No paths or URLs are loaded.
                let lowercase = md.to_ascii_lowercase();
                if lowercase.contains("<img")
                    || lowercase.contains("<iframe")
                    || !screenshots_match(p, path, en, md)
                {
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
        let automation = json["modules"]
            .as_array()
            .unwrap()
            .iter()
            .find(|module| module["id"] == "automation")
            .unwrap()
            .clone();
        json["modules"] = serde_json::json!([automation]);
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
        assert_eq!(c.pages().count(), 21);
        for p in c.pages().filter(|p| p.id != "home") {
            // References and RTT omit duplicated screenshots.
            assert_eq!(
                p.screenshots.is_empty(),
                matches!(p.id.as_str(), "protocol-tests.guide" | "rtt.guide"),
                "{}",
                p.id
            );
            for shot in &p.screenshots {
                let asset = shot.asset().unwrap();
                let image =
                    image::load_from_memory_with_format(asset.bytes, image::ImageFormat::Jpeg)
                        .unwrap();
                assert_eq!(
                    (image.width(), image.height()),
                    (asset.width as u32, asset.height as u32)
                );
            }
            for en in [false, true] {
                assert!(!p.reader_text(en).contains("!["));
                assert!(!p.reader_text(en).trim().is_empty());
            }
        }
        for (query, page) in [
            ("VT100", "uart.guide"),
            ("RFC 2217", "rfc2217.guide"),
            ("RTT", "rtt.guide"),
            ("绘图与 CSV", "plot.guide"),
            ("在线仪表盘", "dashboard.guide"),
        ] {
            assert_eq!(c.results(query, false)[0].page, page);
        }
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
            INDEX.replace("\"id\": \"ota-goodix\"", "\"id\": \"external-media\""),
            INDEX.replace("\"id\": \"ota-goodix\"", "\"id\": \"ota\""),
        ] {
            assert!(Catalog::parse(&invalid).is_none());
        }
    }

    #[test]
    fn both_home_pages_link_to_every_guide_in_the_current_language() {
        let book = catalog().unwrap();
        for en in [false, true] {
            let links = book.home.text(en).lines().filter_map(|line| {
                line.strip_prefix("- [")
                    .and_then(|line| line.split_once("]("))
                    .and_then(|(_, url)| url.strip_suffix(')'))
            });
            let actual: Vec<_> = links
                .map(|url| book.link(&book.home, en, url).unwrap())
                .collect();
            let expected: Vec<_> = book
                .pages()
                .skip(1)
                .map(|p| (Destination::page(&p.id), en))
                .collect();
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn detailed_guides_expose_each_chapter_in_source_order() {
        let book = catalog().unwrap();
        for page in book
            .pages()
            .filter(|page| page.paths.zh.starts_with("help/modules/"))
        {
            for en in [false, true] {
                let mut fence = None;
                let actual = page.text(en).lines().filter_map(|line| {
                    let trimmed = line.trim_start();
                    let marker = trimmed.chars().next().filter(|&marker| {
                        matches!(marker, '`' | '~')
                            && trimmed.starts_with(&marker.to_string().repeat(3))
                    });
                    if let Some(marker) = marker {
                        if fence.is_none() {
                            fence = Some(marker);
                        } else if fence == Some(marker) {
                            fence = None;
                        }
                        return None;
                    }
                    fence.is_none().then(|| line.strip_prefix("## ")).flatten()
                });
                assert!(page.anchors.len() >= 3, "{}", page.id);
                assert!(
                    actual.eq(page.anchors.iter().map(|chapter| chapter.headings.get(en))),
                    "{} en={en}",
                    page.id
                );
            }
        }
    }

    #[test]
    fn protocol_guide_and_test_reference_cross_link_in_each_language() {
        let book = catalog().unwrap();
        let guide = book.page("protocols.guide").unwrap();
        let tests = book.page("protocol-tests.guide").unwrap();
        for (en, suffix) in [(false, ".md"), (true, ".en.md")] {
            let forward = format!("protocol-tests{suffix}");
            let back = format!("protocols{suffix}#typical-inputs");
            assert!(guide.text(en).contains(&format!("]({forward})")));
            assert!(tests.text(en).contains(&format!("]({back})")));
            assert_eq!(
                book.link(guide, en, &forward),
                Some((Destination::page(&tests.id), en))
            );
            let target = Destination {
                page: guide.id.clone(),
                anchor: Some("typical-inputs".into()),
            };
            assert_eq!(book.link(tests, en, &back), Some((target, en)));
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
