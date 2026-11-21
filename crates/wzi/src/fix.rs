use std::path::Path;
use std::process::ExitCode;

use wizc::admission::MeteredVec;
use wizc::api::{FixError, FixedModule, Fixes, WithheldFix};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

use super::{
    CommitChange, Failure, Format, commit_changes, compiler, exit_code, fail, fail_request,
    open_session_with_request, plural,
};

impl From<FixError> for Failure {
    fn from(error: FixError) -> Self {
        match error {
            FixError::Refused { code, message } => Self::Message { code, message },
            FixError::Compiler(error) => Self::Compiler(error),
        }
    }
}

pub(super) fn fix(
    profile: CompilerProfile,
    file: Option<&Path>,
    check_only: bool,
    format: Format,
    offline: bool,
) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let (changes, withheld, output) = match plan_fixes(&request, file, check_only, format, offline)
    {
        Ok(plan) => plan,
        Err(failure) => return fail_request(format, &request, failure),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    if !check_only && let Err(error) = commit_changes(&changes) {
        return fail(format, error);
    }
    output.print();
    exit_code(!withheld && (!check_only || changes.is_empty()))
}

fn plan_fixes(
    request: &CompilerRequest,
    file: Option<&Path>,
    check_only: bool,
    format: Format,
    offline: bool,
) -> Result<(Vec<CommitChange>, bool, compiler::PreparedOutput), Failure> {
    let session = open_session_with_request(request, file, offline)?;
    let Fixes { changed, withheld } = session.fix_all_with_request(request)?;
    let output = fix_report(
        request,
        &changed,
        &withheld,
        check_only,
        matches!(format, Format::Json),
    )?;
    let mut changes = MeteredVec::new();
    for module in changed {
        changes.push(
            request,
            CommitChange {
                old_path: module.old_path,
                new_path: module.new_path,
                original: module.original.into_bytes(),
                source: module.source.into_bytes(),
            },
        )?;
    }
    Ok((changes.items, !withheld.is_empty(), output))
}

fn fix_report(
    request: &CompilerRequest,
    fixed: &[FixedModule],
    withheld: &[WithheldFix],
    check_only: bool,
    json: bool,
) -> Result<compiler::PreparedOutput, CompilerError> {
    struct Shown<'fixed>(&'fixed [FixedModule]);

    impl serde::Serialize for Shown<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.collect_seq(self.0.iter().map(|module| &module.shown))
        }
    }

    #[derive(serde::Serialize)]
    struct Withheld<'fixed> {
        file: &'fixed str,
        package: &'fixed str,
        diagnostics: &'fixed [wizc::diagnostics::Diagnostic],
    }

    #[derive(serde::Serialize)]
    struct Report<'fixed> {
        applied: bool,
        fixed: Shown<'fixed>,
        withheld: Vec<Withheld<'fixed>>,
    }
    let mut output = compiler::Output::new(request)?;
    if json {
        output.stdout().push_json_pretty(&Report {
            applied: !check_only,
            fixed: Shown(fixed),
            withheld: withheld
                .iter()
                .map(|held| Withheld {
                    file: &held.path,
                    package: &held.package,
                    diagnostics: &held.diagnostics,
                })
                .collect(),
        })?;
        output.stdout().push_str("\n")?;
    } else {
        for module in fixed {
            output
                .stdout()
                .push_format(format_args!("{}\n", module.shown))?;
        }
        if check_only && !fixed.is_empty() {
            output.stderr().push_format(format_args!(
                "{} file{} would be fixed\n",
                fixed.len(),
                plural(fixed.len())
            ))?;
        } else if !check_only {
            output.stdout().push_format(format_args!(
                "fixed {} file{}\n",
                fixed.len(),
                plural(fixed.len())
            ))?;
        }
        for held in withheld {
            for diagnostic in &held.diagnostics {
                let rendered = wizc::diagnostics::render(diagnostic, &held.path, &held.source)?;
                output.stderr().push_format(format_args!(
                    "{rendered}\n  = note: not applied: package `{}` owns this file, so fix it there\n\n",
                    held.package
                ))?;
            }
        }
    }
    output.finish()
}
