use wizc::compiler_control::{
    CompilerAnswer, CompilerError, CompilerLimits, CompilerProfile, CompilerRequest,
};

mod admission;
pub(crate) use admission::{
    admit_scalar_collection_owner, admit_scalar_owner, retire_scalar_owner,
};

pub(crate) struct Output<'request> {
    stdout: CompilerAnswer<'request>,
    stderr: CompilerAnswer<'request>,
}

pub(crate) struct PreparedOutput {
    stdout: String,
    stderr: String,
}

impl<'request> Output<'request> {
    pub(crate) fn new(request: &'request CompilerRequest) -> Result<Self, CompilerError> {
        Ok(Self {
            stdout: request.answer()?,
            stderr: request.answer()?,
        })
    }

    pub(crate) fn stdout(&mut self) -> &mut CompilerAnswer<'request> {
        &mut self.stdout
    }

    pub(crate) fn stderr(&mut self) -> &mut CompilerAnswer<'request> {
        &mut self.stderr
    }

    pub(crate) fn finish(self) -> Result<PreparedOutput, CompilerError> {
        Ok(PreparedOutput {
            stdout: self.stdout.finish()?,
            stderr: self.stderr.finish()?,
        })
    }
}

impl PreparedOutput {
    pub(crate) fn print(self) {
        print!("{}", self.stdout);
        eprint!("{}", self.stderr);
    }

    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (String, String) {
        (self.stdout, self.stderr)
    }
}

#[derive(Clone, Debug, Default, clap::Args)]
pub(crate) struct CompilerArgs {
    /// Compiler limits as a JSON object; omitted fields use the supported defaults
    #[arg(long = "compiler-limits", value_name = "JSON", value_parser = parse_profile)]
    limits: Option<CompilerProfile>,
}

impl CompilerArgs {
    pub(crate) fn profile(&self) -> CompilerProfile {
        self.limits.unwrap_or_default()
    }
}

fn parse_profile(text: &str) -> Result<CompilerProfile, String> {
    use serde::{Deserialize, Deserializer};
    struct LimitsObject;
    impl<'de> serde::de::Visitor<'de> for LimitsObject {
        type Value = CompilerLimits;

        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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
mod tests {
    use super::*;

    #[test]
    fn profiles_use_defaults_and_validate_each_limit() {
        assert_eq!(parse_profile("{}").unwrap(), CompilerProfile::default());
        let defaults = serde_json::to_value(CompilerLimits::V1).unwrap();
        for (field, value) in defaults.as_object().unwrap() {
            for limit in [0, value.as_u64().unwrap()] {
                let text = serde_json::json!({ field: limit }).to_string();
                let profile = parse_profile(&text).unwrap();
                let actual = serde_json::to_value(profile.limits()).unwrap();
                assert_eq!(actual[field], limit);
                for other in defaults
                    .as_object()
                    .unwrap()
                    .keys()
                    .filter(|key| *key != field)
                {
                    assert_eq!(actual[other], defaults[other]);
                }
            }
            let text = serde_json::json!({ field: value.as_u64().unwrap() + 1 }).to_string();
            assert!(
                parse_profile(&text)
                    .unwrap_err()
                    .contains("compiler-unsupported-limits")
            );
        }
    }

    #[test]
    fn malformed_unknown_duplicate_and_noninteger_limits_are_refused() {
        for text in [
            "null",
            "[]",
            "true",
            "1",
            "{",
            "{} {}",
            r#"{"unknown": 1}"#,
            r#"{"work": 1, "work": 2}"#,
            r#"{"work": -1}"#,
            r#"{"work": 1.0}"#,
            r#"{"work": "1"}"#,
            r#"{"work": null}"#,
            r#"{"work": 18446744073709551616}"#,
        ] {
            assert!(parse_profile(text).is_err(), "accepted {text}");
        }
    }

    #[test]
    fn temporary_text_methods_preserve_empty_and_nonempty_owner_boundaries() {
        let empty = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(empty.copy_temporary_text("").unwrap(), "");
        assert_eq!(empty.format_temporary_text(format_args!("")).unwrap(), "");
        assert_eq!(empty.usage(), Default::default());
        empty.try_publish().unwrap();

        let measured = CompilerRequest::new(CompilerProfile::default());
        let measured_text = measured.copy_temporary_text("x").unwrap();
        assert_eq!(measured_text, "x");
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        measured.try_publish().unwrap();
        drop(measured_text);

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let exact_text = exact.copy_temporary_text("x").unwrap();
        assert_eq!(exact_text, "x");
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
        drop(exact_text);

        let one_under = CompilerRequest::new(
            CompilerLimits {
                work: usage.work - 1,
                storage: usage.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = one_under.copy_temporary_text("x").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));
    }
}
