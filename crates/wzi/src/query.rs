use std::process::ExitCode;

use clap::builder::{PossibleValue, PossibleValuesParser};
use serde_json::{Value, json};
use wizc::compiler_control::CompilerRequest;
use wizc::service::{OPEN, QUERIES, Query, QueryError, Service, request_error};

use crate::compiler::{CompilerArgs, Output};
use crate::{Failure, Format, console, fail_request};

const QUESTIONS: &[&str] = &[
    "typeAt",
    "expectedType",
    "hover",
    "definition",
    "members",
    "symbols",
    "allowedEffects",
    "holes",
    "fits",
    "contextFor",
];

#[derive(clap::Args)]
pub(super) struct Args {
    #[command(flatten)]
    compiler: CompilerArgs,
    /// Compiler question to ask
    #[arg(value_parser = questions())]
    question: String,
    /// Source path relative to the working directory, or an absolute path
    #[arg(long, value_name = "PATH")]
    file: Option<String>,
    /// Open this whole project; defaults to the current directory when --file is absent
    #[arg(long, value_name = "DIR")]
    root: Option<String>,
    /// One-based line, as in human diagnostics
    #[arg(long, requires_all = ["file", "column"], value_parser = clap::value_parser!(u32).range(1..))]
    line: Option<u32>,
    /// One-based Unicode scalar column
    #[arg(long, requires_all = ["file", "line"], value_parser = clap::value_parser!(u32).range(1..))]
    column: Option<u32>,
}

fn questions() -> PossibleValuesParser {
    PossibleValuesParser::new(
        QUERIES
            .iter()
            .filter(|query| QUESTIONS.contains(&query.name))
            .map(|query| PossibleValue::new(query.name).help(query.summary)),
    )
}

impl Args {
    pub(super) fn run(self) -> ExitCode {
        let mut service = Service::new();
        let profile = self.compiler.profile();
        let open = CompilerRequest::new(profile);
        let question = QUERIES
            .iter()
            .find(|query| query.name == self.question)
            .expect("the CLI accepts only catalogue questions");
        let (target, params) = match self.arguments(&open, question) {
            Ok(arguments) => arguments,
            Err(error) => return failed(&open, error),
        };
        if let Err(error) =
            service.call_prepared_with_request(&open, OPEN, &target, &[], |_| Ok(()))
        {
            return failed(&open, error);
        }

        let request = CompilerRequest::new(profile);
        match service.call_prepared_with_request(&request, question.name, &params, &[], |answer| {
            let mut output = Output::new(&request)?;
            output.stdout().push_json(answer)?;
            output.stdout().push_str("\n")?;
            Ok(output.finish()?)
        }) {
            Ok(output) => console::exit(output.print(), ExitCode::SUCCESS),
            Err(error) => failed(&request, error),
        }
    }

    fn arguments(
        &self,
        request: &CompilerRequest,
        question: &Query,
    ) -> Result<(Value, Value), QueryError> {
        let position = self.line.zip(self.column).zip(self.file.as_deref());
        let params = match (question.params.is_empty(), position) {
            (false, Some(((line, column), file))) => {
                json!({ "file": file, "line": line - 1, "column": column - 1 })
            }
            (true, None) if self.file.is_none() || self.root.is_none() => json!({}),
            (true, _) => {
                return Err(request_error(
                    request,
                    format_args!(
                        "`{}` takes one target (`--root` or `--file`) and no position",
                        question.name
                    ),
                ));
            }
            (false, None) => {
                return Err(request_error(
                    request,
                    format_args!(
                        "`{}` needs `--file`, `--line` and `--column`",
                        question.name
                    ),
                ));
            }
        };
        let target = match (self.root.as_deref(), self.file.as_deref()) {
            (Some(root), _) => json!({ "root": root }),
            (None, Some(file)) => json!({ "file": file }),
            (None, None) => json!({ "root": "." }),
        };
        Ok((target, params))
    }
}

fn failed(request: &CompilerRequest, error: QueryError) -> ExitCode {
    let failure = match error {
        QueryError::Request(message) => Failure::Message {
            code: "query-failed",
            message,
        },
        QueryError::Compiler(error) => Failure::Compiler(error),
    };
    fail_request(Format::Json, request, failure)
}
