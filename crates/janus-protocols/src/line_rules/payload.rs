use super::{ENGINE_LIMIT, MAX_PATTERN, PayloadSelector};
use crate::CodecError;
use regex::{Regex, RegexBuilder};

pub(crate) enum Selector {
    Whole,
    AfterLiteral(String),
    Capture(Regex),
}

impl Selector {
    pub(crate) fn new(value: PayloadSelector) -> Result<Self, CodecError> {
        let invalid = CodecError::InvalidField;
        match value {
            PayloadSelector::Whole => Ok(Self::Whole),
            PayloadSelector::AfterLiteral(marker)
                if !marker.trim().is_empty()
                    && marker.len() <= 128
                    && !marker.contains(['\r', '\n', '\0']) =>
            {
                Ok(Self::AfterLiteral(marker))
            }
            PayloadSelector::RegexCapture(pattern)
                if !pattern.is_empty()
                    && pattern.len() <= MAX_PATTERN
                    && !pattern.contains(['\r', '\n', '\0']) =>
            {
                let regex = RegexBuilder::new(&pattern)
                    .size_limit(ENGINE_LIMIT)
                    .dfa_size_limit(ENGINE_LIMIT)
                    .build()
                    .map_err(|_| invalid)?;
                if regex.captures_len() > 33 || !regex.capture_names().any(|n| n == Some("payload"))
                {
                    return Err(invalid);
                }
                Ok(Self::Capture(regex))
            }
            _ => Err(invalid),
        }
    }

    pub(crate) fn select<'a>(&self, line: &'a str) -> Option<&'a str> {
        let payload = match self {
            Self::Whole => return Some(line),
            Self::AfterLiteral(marker) => line.split_once(marker)?.1.trim(),
            Self::Capture(pattern) => pattern.captures(line)?.name("payload")?.as_str().trim(),
        };
        (!payload.is_empty()).then_some(payload)
    }
}

/// Only whole alphabetic tokens (not substrings, dates, hex or malformed numbers)
/// count as absent. Call only after numeric parsing has rejected the token.
pub(crate) fn is_placeholder(value: &str) -> bool {
    let value = value.trim();
    value.is_empty()
        || (value.bytes().all(|b| b.is_ascii_alphabetic())
            && !["nan", "inf", "infinity"]
                .iter()
                .any(|v| value.eq_ignore_ascii_case(v)))
}
