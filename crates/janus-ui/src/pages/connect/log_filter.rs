use regex::{Regex, RegexBuilder};
use std::fmt;

const MAX_PATTERN_BYTES: usize = 1024;
const MAX_RULES: usize = 16;
const REGEX_SIZE_LIMIT: usize = 256 * 1024;
const REGEX_DFA_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Plain,
    Extended,
    Regex,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Logic {
    #[default]
    All,
    Any,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Rule {
    pub pattern: String,
    pub mode: Mode,
    pub case_sensitive: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ErrorKind {
    Empty,
    PatternTooLong,
    TooManyRules,
    Encoding,
    Escape,
    Regex,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompileError {
    pub rule_index: usize,
    pub kind: ErrorKind,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Rule {}: {:?}", self.rule_index + 1, self.kind)
    }
}

impl std::error::Error for CompileError {}

#[derive(Debug)]
enum Pattern {
    Plain(String, bool),
    Extended(Vec<u8>, bool),
    Regex(Regex),
}

#[derive(Debug)]
pub(crate) struct Matcher {
    rules: Vec<Pattern>,
    logic: Logic,
}

impl Matcher {
    pub(crate) fn compile(
        rules: &[Rule],
        logic: Logic,
        encode: impl Fn(&str) -> Result<Vec<u8>, &'static str>,
    ) -> Result<Self, CompileError> {
        if rules.len() > MAX_RULES {
            return Err(CompileError {
                rule_index: MAX_RULES,
                kind: ErrorKind::TooManyRules,
            });
        }
        let rules = rules
            .iter()
            .enumerate()
            .map(|(rule_index, rule)| {
                compile_rule(rule, &encode).map_err(|kind| CompileError { rule_index, kind })
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { rules, logic })
    }

    /// Inputs must represent the same individual record. No state crosses records.
    pub(crate) fn matches(&self, text: &str, raw: &[u8]) -> bool {
        self.matches_fields(&[(Some(text), raw)])
    }

    /// Separate fields of one record; no pattern can bridge a field boundary.
    pub(crate) fn matches_fields(&self, fields: &[(Option<&str>, &[u8])]) -> bool {
        if self.rules.is_empty() {
            return true;
        }
        let mut folded = vec![None; fields.len()];
        let mut matched = |pattern: &Pattern| {
            fields
                .iter()
                .zip(&mut folded)
                .any(|(&(text, raw), folded)| match pattern {
                    Pattern::Plain(pattern, true) => {
                        text.is_some_and(|text| text.contains(pattern))
                    }
                    Pattern::Plain(pattern, false) => text.is_some_and(|text| {
                        folded
                            .get_or_insert_with(|| text.to_lowercase())
                            .contains(pattern)
                    }),
                    Pattern::Extended(pattern, sensitive) => {
                        raw.windows(pattern.len()).any(|window| {
                            if *sensitive {
                                window == pattern
                            } else {
                                window.eq_ignore_ascii_case(pattern)
                            }
                        })
                    }
                    Pattern::Regex(regex) => text.is_some_and(|text| regex.is_match(text)),
                })
        };
        match self.logic {
            Logic::All => self.rules.iter().all(&mut matched),
            Logic::Any => self.rules.iter().any(matched),
        }
    }
}

fn compile_rule(
    rule: &Rule,
    encode: &impl Fn(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Pattern, ErrorKind> {
    let pattern = rule.pattern.as_str();
    if pattern.is_empty() {
        return Err(ErrorKind::Empty);
    }
    if pattern.len() > MAX_PATTERN_BYTES {
        return Err(ErrorKind::PatternTooLong);
    }
    Ok(match rule.mode {
        Mode::Plain => Pattern::Plain(
            if rule.case_sensitive {
                pattern.into()
            } else {
                pattern.to_lowercase()
            },
            rule.case_sensitive,
        ),
        Mode::Extended => Pattern::Extended(extended(pattern, encode)?, rule.case_sensitive),
        Mode::Regex => Pattern::Regex(
            RegexBuilder::new(pattern)
                .case_insensitive(!rule.case_sensitive)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_DFA_LIMIT)
                .build()
                .map_err(|_| ErrorKind::Regex)?,
        ),
    })
}

fn extended(
    mut text: &str,
    encode: &impl Fn(&str) -> Result<Vec<u8>, &'static str>,
) -> Result<Vec<u8>, ErrorKind> {
    let mut bytes = Vec::new();
    loop {
        let (literal, escape) = match text.split_once('\\') {
            Some((literal, escape)) => (literal, Some(escape)),
            None => (text, None),
        };
        if !literal.is_empty() {
            bytes.extend(encode(literal).map_err(|_| ErrorKind::Encoding)?);
        }
        let Some(escape) = escape else {
            break;
        };
        let mut chars = escape.chars();
        let byte = match chars.next() {
            Some('n') => b'\n',
            Some('r') => b'\r',
            Some('t') => b'\t',
            Some('0') => 0,
            Some('\\') => b'\\',
            Some('x') => {
                let high = chars.next().and_then(|c| c.to_digit(16));
                let low = chars.next().and_then(|c| c.to_digit(16));
                match (high, low) {
                    (Some(high), Some(low)) => ((high << 4) | low) as u8,
                    _ => return Err(ErrorKind::Escape),
                }
            }
            Some(_) => return Err(ErrorKind::Escape),
            None => return Err(ErrorKind::Escape),
        };
        bytes.push(byte);
        if bytes.len() > MAX_PATTERN_BYTES {
            return Err(ErrorKind::PatternTooLong);
        }
        text = chars.as_str();
    }
    if bytes.is_empty() {
        return Err(ErrorKind::Empty);
    }
    if bytes.len() > MAX_PATTERN_BYTES {
        return Err(ErrorKind::PatternTooLong);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(mode: Mode, pattern: &str, case_sensitive: bool) -> Rule {
        Rule {
            pattern: pattern.into(),
            mode,
            case_sensitive,
        }
    }

    fn compile(rules: &[Rule], logic: Logic) -> Result<Matcher, CompileError> {
        Matcher::compile(rules, logic, |s| Ok(s.as_bytes().to_vec()))
    }

    #[test]
    fn plain_treats_metacharacters_literally_and_respects_case() {
        let insensitive = compile(&[rule(Mode::Plain, "É[.*]", false)], Logic::All).unwrap();
        assert!(insensitive.matches("é[.*]", b""));
        assert!(!insensitive.matches("Évalue", b""));
        let sensitive = compile(&[rule(Mode::Plain, "É", true)], Logic::All).unwrap();
        assert!(!sensitive.matches("é", b""));
    }

    #[test]
    fn extended_preserves_raw_bytes_and_uses_literal_encoder() {
        let r = rule(Mode::Extended, r"é\n\r\t\0\xff\\A", false);
        let m =
            Matcher::compile(&[r], Logic::All, |s| Ok(s.replace('é', "E").into_bytes())).unwrap();
        assert!(m.matches("", b"e\n\r\t\0\xff\\a"));
        assert!(!m.matches("e", b"e\n\r\t\0\xfe\\a"));
    }

    #[test]
    fn rejects_invalid_and_oversized_patterns() {
        let unrepresentable =
            Matcher::compile(&[rule(Mode::Extended, "字", true)], Logic::All, |_| {
                Err("encoding")
            })
            .unwrap_err();
        assert_eq!(unrepresentable.kind, ErrorKind::Encoding);
        let count = vec![Rule::default(); MAX_RULES + 1];
        assert_eq!(
            compile(&count, Logic::All).unwrap_err().kind,
            ErrorKind::TooManyRules
        );
        let regex = compile(&[rule(Mode::Regex, "^$", false)], Logic::All).unwrap();
        assert!(!regex.matches_fields(&[(None, b"\xff")]));
        assert!(regex.matches_fields(&[(Some(""), b"")]));
        for pattern in ["", r"\x", r"\xG1", r"\q", "\\"] {
            assert!(compile(&[rule(Mode::Extended, pattern, true)], Logic::All).is_err());
        }
        assert!(compile(&[rule(Mode::Plain, &"é".repeat(513), false)], Logic::All).is_err());
        for pattern in ["(", "a{2000000}"] {
            assert_eq!(
                compile(&[rule(Mode::Regex, pattern, false)], Logic::Any)
                    .unwrap_err()
                    .rule_index,
                0
            );
        }
    }

    #[test]
    fn combinations_match_a_record_without_crossing_fields() {
        let rules = [
            rule(Mode::Plain, "foo", false),
            rule(Mode::Regex, "^bar$", false),
        ];
        let all = compile(&rules, Logic::All).unwrap();
        let any = compile(&rules, Logic::Any).unwrap();
        assert!(all.matches_fields(&[(Some("FOO"), b""), (Some("BAR"), b"")]));
        assert!(!all.matches("BAR", b""));
        assert!(any.matches("BAR", b""));
        let cross = compile(&[rule(Mode::Regex, "foobar", true)], Logic::Any).unwrap();
        assert!(!cross.matches_fields(&[(Some("foo"), b""), (Some("bar"), b"")]));
        assert!(compile(&[], Logic::Any).unwrap().matches("", b""));
    }
}
