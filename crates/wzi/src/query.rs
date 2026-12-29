use std::process::ExitCode;

use clap::builder::{PossibleValue, PossibleValuesParser};
use serde_json::{Value, json};
use wizc::api::{Fit, HoleAt, Location};
use wizc::compiler_control::CompilerRequest;
use wizc::service::{OPEN, QUERIES, Query, QueryAnswer, QueryError, Service, request_error};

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
    "graphHash",
];

#[derive(clap::Args)]
pub(super) struct Args {
    #[command(flatten)]
    compiler: CompilerArgs,
    /// Compiler question to ask
    #[arg(value_parser = questions())]
    question: String,
    /// For fits and holes, omit the full catalogue of names in scope
    #[arg(long)]
    brief: bool,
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
            match (self.brief, answer) {
                (true, QueryAnswer::Fits(hole)) => {
                    output.stdout().push_json(&hole.as_ref().map(Brief::from))?;
                }
                (true, QueryAnswer::Holes(holes)) => {
                    output.stdout().push_json(&BriefHoles(holes))?;
                }
                _ => output.stdout().push_json(answer)?,
            }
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
        if self.brief && !matches!(question.name, "fits" | "holes") {
            return Err(request_error(
                request,
                format_args!("`--brief` applies to `fits` and `holes`"),
            ));
        }
        let position = self.line.zip(self.column).zip(self.file.as_deref());
        let params = match (question.params, position) {
            ([], None) if self.file.is_none() || self.root.is_none() => json!({}),
            ([], _) => {
                return Err(request_error(
                    request,
                    format_args!(
                        "`{}` takes one target (`--root` or `--file`) and no position",
                        question.name
                    ),
                ));
            }
            ([param], _) if param.name == "file" => {
                let (Some(file), None) = (self.file.as_deref(), position) else {
                    return Err(request_error(
                        request,
                        format_args!("`{}` needs `--file` and no position", question.name),
                    ));
                };
                json!({ "file": file })
            }
            (_, Some(((line, column), file))) => {
                json!({ "file": file, "line": line - 1, "column": column - 1 })
            }
            (_, None) => {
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

#[derive(serde::Serialize)]
struct Brief<'answer> {
    at: &'answer Location,
    expected: &'answer str,
    allowed_effects: &'answer [String],
    fits: &'answer [Fit],
}

impl<'answer> From<&'answer HoleAt> for Brief<'answer> {
    fn from(hole: &'answer HoleAt) -> Self {
        Self {
            at: &hole.at,
            expected: &hole.expected,
            allowed_effects: &hole.allowed_effects,
            fits: &hole.fits,
        }
    }
}

struct BriefHoles<'answer>(&'answer [HoleAt]);

impl serde::Serialize for BriefHoles<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.0.iter().map(Brief::from))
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
