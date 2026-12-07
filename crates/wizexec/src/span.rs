//! How a span serializes in every report, for the builds that serialize.

use serde::Serialize;
use wizir::span::{At, Span};

#[derive(Serialize, Debug)]
#[serde(remote = "Span")]
pub struct SpanFields {
    pub start: u32,
    pub end: u32,
}

#[derive(Serialize, Debug)]
#[serde(remote = "At")]
pub struct AtFields {
    pub line: u32,
    pub column: u32,
}

pub fn optional<S: serde::Serializer>(
    span: &Option<Span>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Shown(#[serde(with = "SpanFields")] Span);
    span.map(Shown).serialize(serializer)
}
