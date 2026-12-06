use std::path::Path;
use std::process::ExitCode;

use wizc::admission::MeteredVec;
use wizc::api::{FixError, FixedModule, Fixes, WithheldFix};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::level::Level;

use super::{
    CommitChange, Failure, Format, commit_changes, compiler, console, exit_code, fail,
    fail_request, open_session_with_request, plural,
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
    to: Option<&str>,
    format: Format,
    offline: bool,
) -> ExitCode {
    let request = CompilerRequest::new(profile);
    let planned = match to {
        Some(level) => plan_migration(&request, file, level, check_only, format, offline),
        None => plan_fixes(&request, file, check_only, format, offline),
    };
    let (changes, withheld, output) = match planned {
        Ok(plan) => plan,
        Err(failure) => return fail_request(format, &request, failure),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    if !check_only && let Err(error) = commit_changes(&changes) {
        return fail(format, error);
    }
    console::exit(
        output.print(),
        exit_code(!withheld && (!check_only || changes.is_empty())),
    )
}

type Plan = (Vec<CommitChange>, bool, compiler::PreparedOutput);

fn plan_fixes(
    request: &CompilerRequest,
    file: Option<&Path>,
    check_only: bool,
    format: Format,
    offline: bool,
) -> Result<Plan, Failure> {
    let session = open_session_with_request(request, file, offline)?;
    let fixes = session.fix_all_with_request(request)?;
    planned(request, fixes, None, check_only, format)
}

// The manifest's new level is committed with the modules, so a failure leaves the project at its old level.
fn plan_migration(
    request: &CompilerRequest,
    file: Option<&Path>,
    level: &str,
    check_only: bool,
    format: Format,
    offline: bool,
) -> Result<Plan, Failure> {
    let Some(to) = Level::parse(level) else {
        return Err(Failure::Message {
            code: "unsupported-level",
            message: format!(
                "toolchain {} reads language level {}, not `{level}`",
                env!("CARGO_PKG_VERSION"),
                Level::listed()
            ),
        });
    };
    let root = match file {
        None => Path::new("."),
        Some(path) if path.is_dir() => path,
        Some(path) => {
            return Err(Failure::Message {
                code: "no-level-to-migrate",
                message: format!(
                    "{} is a file: `wzi fix --to` moves a whole package project",
                    path.display()
                ),
            });
        }
    };
    let manifest = root.join(wizc::package::PACKAGE_FILE);
    let original = std::fs::read(&manifest)
        .and_then(wizc::diagnostics::utf8)
        .map_err(|error| Failure::Message {
            code: "no-level-to-migrate",
            message: format!(
                "cannot read {}: {}: only a package project names a language level",
                manifest.display(),
                wizc::diagnostics::io_reason(&error)
            ),
        })?;
    let source = wizc::package::with_level(request, &original, to)?;
    let session = open_session_with_request(request, Some(root), offline)?;
    let fixes = session.migrate_with_request(request, to)?;
    let change = CommitChange {
        old_path: manifest.clone(),
        new_path: manifest,
        original: original.into_bytes(),
        source: source.into_bytes(),
    };
    planned(request, fixes, Some(change), check_only, format)
}

fn planned(
    request: &CompilerRequest,
    Fixes { changed, withheld }: Fixes,
    manifest: Option<CommitChange>,
    check_only: bool,
    format: Format,
) -> Result<Plan, Failure> {
    let output = fix_report(
        request,
        &changed,
        &withheld,
        check_only,
        matches!(format, Format::Json),
    )?;
    let mut changes = MeteredVec::new();
    if let Some(manifest) = manifest {
        changes.push(request, manifest)?;
    }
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
