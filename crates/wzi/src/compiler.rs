use std::fmt;

use wizhost::console::WriteFailure;

use wizc::compiler_control::{
    CompilerAnswer, CompilerError, CompilerLimits, CompilerProfile, CompilerRequest,
};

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
    pub(super) fn print(self) -> Result<(), WriteFailure> {
        wizhost::console::out!("{}", self.stdout)?;
        wizhost::console::eout!("{}", self.stderr)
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
