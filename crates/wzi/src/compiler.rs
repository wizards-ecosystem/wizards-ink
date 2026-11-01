mod admission;

pub(super) use admission::{
    admit_scalar_collection_owner, admit_scalar_owner, charge_collection_retirement_walk,
    charge_lookup, charge_owned_text_retirement_walk, checked_capacity, checked_sum, request_size,
    retire_scalar_owner, scalar_retirement_work,
};

use std::fmt;

use wizc::compiler_control::{
    CompilerAnswer, CompilerError, CompilerLimits, CompilerProfile, CompilerRequest,
};

pub(super) struct MeteredVec<T> {
    pub(super) items: Vec<T>,
    pub(super) capacity: u64,
}

impl<T> MeteredVec<T> {
    pub(super) fn new() -> Self {
        Self {
            items: Vec::new(),
            capacity: 0,
        }
    }

    pub(super) fn push(&mut self, request: &CompilerRequest, item: T) -> Result<(), CompilerError> {
        if self.capacity == 0 {
            admit_scalar_collection_owner(request)?;
        }
        admit_scalar_owner(request)?;
        request.push_vec(&mut self.items, &mut self.capacity, item)
    }
}

pub(super) struct Output<'request> {
    stdout: CompilerAnswer<'request>,
    stderr: CompilerAnswer<'request>,
}

impl<'request> Output<'request> {
    pub(super) fn new(request: &'request CompilerRequest) -> Result<Self, CompilerError> {
        Ok(Self {
            stdout: request.answer()?,
            stderr: request.answer()?,
        })
    }

    pub(super) fn stdout(&mut self) -> &mut CompilerAnswer<'request> {
        &mut self.stdout
    }

    pub(super) fn stderr(&mut self) -> &mut CompilerAnswer<'request> {
        &mut self.stderr
    }

    pub(super) fn finish(self) -> Result<PreparedOutput, CompilerError> {
        Ok(PreparedOutput {
            stdout: self.stdout.finish()?,
            stderr: self.stderr.finish()?,
        })
    }
}

pub(super) struct PreparedOutput {
    stdout: String,
    stderr: String,
}

impl PreparedOutput {
    pub(super) fn print(self) {
        print!("{}", self.stdout);
        eprint!("{}", self.stderr);
    }

    #[cfg(test)]
    pub(super) fn into_parts(self) -> (String, String) {
        (self.stdout, self.stderr)
    }
}

#[derive(Clone, Default, Debug, clap::Args)]
pub(super) struct CompilerArgs {
    /// Compiler limits as a JSON object; omitted fields use the supported defaults
    #[arg(long = "compiler-limits", value_name = "JSON", value_parser = parse_profile)]
    limits: Option<CompilerProfile>,
}

impl CompilerArgs {
    pub(super) fn profile(&self) -> CompilerProfile {
        self.limits.unwrap_or_default()
    }
}

fn parse_profile(text: &str) -> Result<CompilerProfile, String> {
    use serde::{Deserialize, Deserializer};
    struct LimitsObject;
    impl<'de> serde::de::Visitor<'de> for LimitsObject {
        type Value = CompilerLimits;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a compiler limits object")
        }

        fn visit_map<M: serde::de::MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
            CompilerLimits::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }
    let mut decoder = serde_json::Deserializer::from_str(text);
    let limits = (&mut decoder)
        .deserialize_map(LimitsObject)
        .map_err(|error| error.to_string())?;
    decoder.end().map_err(|error| error.to_string())?;
    limits
        .validate()
        .map_err(|error| format!("{}: {error}", error.code()))
}

#[cfg(test)]
mod tests;

pub(super) fn charge_scalar_collection_retirement_walk(
    request: &CompilerRequest,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    if capacity == 0 {
        return Ok(());
    }
    charge_collection_retirement_walk(request, length)?;
    request.poll()
}

pub(super) fn charge_owned_path_retirement_walk(
    request: &CompilerRequest,
) -> Result<(), CompilerError> {
    request.work(1)
}
