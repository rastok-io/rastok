//! Protocol-neutral HTTP values shared by the client and server Drivers.

use crate::envelope::Data;
use crate::value::Value;

/// One HTTP version selected from a contract's ordered preference.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HttpVersion {
    Http1,
    Http2,
    Http3,
}

impl HttpVersion {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "http/1.1" => Some(Self::Http1),
            "http/2" => Some(Self::Http2),
            "http/3" => Some(Self::Http3),
            _ => None,
        }
    }

    pub(crate) const fn observation(self) -> &'static str {
        match self {
            Self::Http1 => "http/1.1",
            Self::Http2 => "http/2",
            Self::Http3 => "http/3",
        }
    }
}

/// A raw header is preserved separately even if its MIME syntax is invalid.
#[derive(Debug)]
pub(crate) struct ContentTypeTooLong;

/// A length refusal is a refusal of delivery, not an absent metadata field.
pub(crate) fn received_content_type(
    headers: &std::collections::BTreeMap<String, Vec<Vec<u8>>>,
) -> Result<Option<String>, ContentTypeTooLong> {
    let Some(values) = headers.get("content-type") else {
        return Ok(None);
    };
    let max = crate::envelope::CONTENT_TYPE_MAX_CHARS as usize;
    for raw in values {
        if raw.len() > max
            && std::str::from_utf8(raw).map_or(raw.len(), |s| s.chars().count()) > max
        {
            return Err(ContentTypeTooLong);
        }
    }
    let [only] = values.as_slice() else {
        return Ok(None);
    };
    match std::str::from_utf8(only)
        .ok()
        .map(crate::datatype::canonical_media_type)
    {
        Some(Ok(canonical)) => Ok(Some(canonical)),
        Some(Err(crate::datatype::MediaTypeError::TooLong)) => Err(ContentTypeTooLong),
        _ => Ok(None),
    }
}

/// Decodes one complete HTTP body under the sheet-selected logical codec.
pub(crate) fn decode_body(codec: &str, body: Vec<u8>) -> Option<Data> {
    match codec {
        "bytes" => Some(Data::materialized(Value::Bytes(body))),
        "string" => String::from_utf8(body)
            .ok()
            .map(Value::String)
            .map(Data::materialized),
        "json" => {
            let text = String::from_utf8(body).ok()?;
            let (value, used) = rastok_core::json::parse_value(&text).ok()?;
            text.get(used..)?
                .chars()
                .all(|character| character.is_ascii_whitespace())
                .then_some(Data::materialized(value))
        }
        _ => None,
    }
}
