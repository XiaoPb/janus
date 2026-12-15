use regex_automata::{
    Input, MatchKind,
    dfa::{dense, regex::Regex},
    nfa::thompson,
    util::syntax,
};
use serde::{Deserialize, Serialize};
use std::{fmt::Write, ops::Range, sync::Arc};

#[derive(Clone, Debug)]
pub struct Matcher(Arc<Regex>);
impl Matcher {
    pub fn new(mode: &str, pattern: &str) -> Result<Self, String> {
        if pattern.is_empty() || pattern.len() > 1024 {
            return Err("invalid pattern size".into());
        }
        let mut expr = String::new();
        match mode.to_ascii_lowercase().as_str() {
            "regex" | "regexp" => expr.push_str(pattern),
            "hex" => {
                let v: Vec<_> = pattern
                    .bytes()
                    .filter(|c| !c.is_ascii_whitespace())
                    .collect();
                for b in v.chunks(2) {
                    if b == b"??" {
                        expr.push('.')
                    } else if b.len() == 2 && b.iter().all(u8::is_ascii_hexdigit) {
                        write!(expr, "\\x{}{}", b[0] as char, b[1] as char).unwrap()
                    } else {
                        return Err("invalid HEX pattern".into());
                    }
                }
            }
            "text" | "literal" | "ascii" | "wildcard" | "glob" => {
                let wild =
                    mode.eq_ignore_ascii_case("wildcard") || mode.eq_ignore_ascii_case("glob");
                for b in pattern.bytes() {
                    match b {
                        b'?' if wild => expr.push('.'),
                        b'*' if wild => expr.push_str(".*"),
                        _ => write!(expr, "\\x{b:02x}").unwrap(),
                    }
                }
            }
            _ => return Err("unknown match mode".into()),
        }
        let hir = regex_syntax::ParserBuilder::new()
            .utf8(false)
            .unicode(false)
            .build()
            .parse(&expr)
            .map_err(|e| e.to_string())?;
        if hir.properties().minimum_len().unwrap_or(0) == 0
            || !hir.properties().look_set().is_empty()
        {
            return Err("empty match or unsupported stream assertion".into());
        }
        let regex = Regex::builder()
            .syntax(
                syntax::Config::new()
                    .unicode(false)
                    .utf8(false)
                    .dot_matches_new_line(true),
            )
            .thompson(
                thompson::Config::new()
                    .utf8(false)
                    .nfa_size_limit(Some(256 * 1024)),
            )
            .dense(
                dense::Config::new()
                    .match_kind(MatchKind::All)
                    .dfa_size_limit(Some(512 * 1024))
                    .determinize_size_limit(Some(1024 * 1024)),
            )
            .build(&expr)
            .map_err(|e| e.to_string())?;
        Ok(Self(Arc::new(regex)))
    }
    pub fn find(&self, bytes: &[u8]) -> Option<Range<usize>> {
        self.0
            .find(Input::new(bytes).earliest(true))
            .map(|m| m.range())
    }
}
#[derive(Debug, Default, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplyRule {
    pub mode: String,
    pub pattern: String,
    pub reply: Vec<u8>,
    pub delay_ms: u64,
    pub cooldown_ms: u64,
    pub limit: Option<u64>,
}
impl From<&super::Rule> for ReplyRule {
    fn from(r: &super::Rule) -> Self {
        Self {
            mode: r.mode.clone(),
            pattern: r.pattern.clone(),
            reply: r.reply.clone(),
            delay_ms: r.delay_ms,
            cooldown_ms: r.cooldown_ms,
            limit: (r.max_hits != 0).then_some(r.max_hits),
        }
    }
}
/// Select the earliest ending pattern, then the first rule in UI order.
pub fn first_match(matchers: &[Matcher], bytes: &[u8]) -> Option<(usize, Range<usize>)> {
    matchers
        .iter()
        .enumerate()
        .filter_map(|(i, m)| m.find(bytes).map(|r| (i, r)))
        .min_by_key(|(i, r)| (r.end, *i))
}
