//! An executable's launch record: the launch `wzi build` computed from the checked source and the execution
//! profile, which the executable enforces and cannot widen ([ADR-0230] item 8).

use std::collections::BTreeSet;
use std::fmt;

use crate::execution::{ConfigurationError, ExecutionOptions, ExecutionProfile};

use super::{Bound, Launch, RootGrant};

pub const MAGIC: [u8; 8] = *b"WIZLNCH\0";
pub const VERSION: u32 = 1;

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LaunchRecord {
    pub launch: Launch,
    pub profile: ExecutionProfile,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RecordError {
    Malformed {
        offset: usize,
        reason: &'static str,
    },
    Configuration(ConfigurationError),
    /// A launch the record has no field for: one that opens a binding or a component.
    Unrepresentable,
}

impl fmt::Display for RecordError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { offset, reason } => {
                write!(
                    formatter,
                    "invalid launch record at byte {offset}: {reason}"
                )
            }
            Self::Configuration(error) => write!(formatter, "{error}"),
            Self::Unrepresentable => formatter.write_str(
                "a launch that opens a native binding or a component has no launch record",
            ),
        }
    }
}

impl std::error::Error for RecordError {}

impl LaunchRecord {
    pub fn encode(&self) -> Result<Vec<u8>, RecordError> {
        let launch = &self.launch;
        #[cfg(not(target_family = "wasm"))]
        let components = launch.components.is_some();
        #[cfg(target_family = "wasm")]
        let components = false;
        if !launch.natives.is_empty() || !launch.opens.is_empty() || components {
            return Err(RecordError::Unrepresentable);
        }
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.profile.max_call_depth().to_le_bytes());
        put_len(&mut out, launch.root.effects.len());
        for effect in &launch.root.effects {
            put_text(&mut out, effect);
        }
        put_len(&mut out, launch.root.bounds.len());
        for bound in &launch.root.bounds {
            put_text(&mut out, &bound.effect);
            put_text(&mut out, &bound.target);
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RecordError> {
        let mut reader = Reader { bytes, at: 0 };
        if reader.take::<8>()? != MAGIC {
            return Err(reader.error("not a launch record"));
        }
        if reader.u32()? != VERSION {
            return Err(reader.error("a launch record version this runtime does not read"));
        }
        let profile = ExecutionOptions {
            max_call_depth: reader.u32()?,
        }
        .validate()
        .map_err(RecordError::Configuration)?;
        let count = reader.count()?;
        let mut effects = Vec::with_capacity(count);
        for _ in 0..count {
            effects.push(reader.text()?);
        }
        let count = reader.count()?;
        let mut bounds = Vec::with_capacity(count);
        for _ in 0..count {
            bounds.push(Bound {
                effect: reader.text()?,
                target: reader.text()?,
            });
        }
        if reader.at != bytes.len() {
            return Err(reader.error("bytes after the launch record"));
        }
        Ok(Self {
            launch: Launch::new(RootGrant::new(effects, bounds), Vec::new(), BTreeSet::new()),
            profile,
        })
    }
}

fn put_len(out: &mut Vec<u8>, len: usize) {
    out.extend_from_slice(&(len as u32).to_le_bytes());
}

fn put_text(out: &mut Vec<u8>, text: &str) {
    put_len(out, text.len());
    out.extend_from_slice(text.as_bytes());
}

struct Reader<'bytes> {
    bytes: &'bytes [u8],
    at: usize,
}

impl Reader<'_> {
    fn error(&self, reason: &'static str) -> RecordError {
        RecordError::Malformed {
            offset: self.at,
            reason,
        }
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], RecordError> {
        let taken = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.first_chunk::<N>())
            .copied()
            .ok_or_else(|| self.error("the record ends inside a field"))?;
        self.at += N;
        Ok(taken)
    }

    fn u32(&mut self) -> Result<u32, RecordError> {
        self.take().map(u32::from_le_bytes)
    }

    /// A count of items of at least four bytes each, refused when the rest of the record cannot hold them.
    fn count(&mut self) -> Result<usize, RecordError> {
        let count = self.u32()? as usize;
        if count.saturating_mul(4) > self.bytes.len() - self.at {
            return Err(self.error("a count past the end of the record"));
        }
        Ok(count)
    }

    fn text(&mut self) -> Result<String, RecordError> {
        let len = self.u32()? as usize;
        let text = self
            .bytes
            .get(self.at..)
            .and_then(|rest| rest.get(..len))
            .ok_or_else(|| self.error("a name past the end of the record"))?;
        let text = std::str::from_utf8(text).map_err(|_| self.error("a name that is not UTF-8"))?;
        self.at += len;
        Ok(text.to_string())
    }
}
