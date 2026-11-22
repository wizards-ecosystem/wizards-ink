use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wizc::admission::{
    MeteredVec, charge_owned_text_retirement_walk, charge_scalar_collection_retirement_walk,
};
use wizc::api::RetireWithRequest;
use wizc::compiler_control::{CompilerAnswer, CompilerError, CompilerProfile, CompilerRequest};
use wizc::diagnostics::{Diagnostic, FixIt, Label, Severity};
use wizc::level::Level;
use wizc::project;
use wizc::project::{FormatSource, LoadError};

use super::{
    CommitChange, Format, commit_changes, compiler, exit_code, fail, fail_request, plural,
};

#[derive(serde::Serialize)]
#[serde(untagged)]
enum Problem {
    Failure {
        code: &'static str,
        error: String,
        file: String,
    },
    Diagnostic {
        code: &'static str,
        file: String,
        fixits: Vec<FixIt>,
        labels: Vec<Label>,
        message: String,
        severity: Severity,
        span: wizc::span::Span,
    },
}

#[derive(serde::Serialize)]
struct Report<'changed> {
    applied: bool,
    changed: &'changed [String],
    checked: usize,
    problems: &'changed [Problem],
}

struct FormatRun<'request> {
    request: &'request CompilerRequest,
    json: bool,
    output: compiler::Output<'request>,
    changed: MeteredVec<String>,
    changes: MeteredVec<CommitChange>,
    problems: MeteredVec<Problem>,
    checked: usize,
    failed: bool,
}

impl<'request> FormatRun<'request> {
    fn new(request: &'request CompilerRequest, json: bool) -> Result<Self, CompilerError> {
        Ok(Self {
            request,
            json,
            output: compiler::Output::new(request)?,
            changed: MeteredVec::new(),
            changes: MeteredVec::new(),
            problems: MeteredVec::new(),
            checked: 0,
            failed: false,
        })
    }

    fn format_source(
        &mut self,
        db: &wizc::RootDatabase,
        source: FormatSource,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        request.work(1)?;
        self.checked += 1;
        let (name, file) = source.into_parts_with_request(request)?;
        let (target, source) = match file {
            Ok(file) => file.into_parts_with_request(request)?,
            Err(error) => return self.record_unreadable(name, error),
        };
        let level = level_of(request, &target)?;
        let target_name = project::path_display_with_request(request, &target)?;
        let formatted =
            wizc::fmt::format_file_with_request(request, db, &target_name, &source, level);
        if request.poll().is_ok() {
            charge_owned_text_retirement_walk(request, &target_name)?;
        }
        drop(target_name);
        match formatted {
            Ok(formatted) => {
                if request.text_eq(&formatted, &source)? {
                    for text in [&formatted, &source, &name] {
                        charge_owned_text_retirement_walk(request, text)?;
                    }
                    request.work(1)
                } else {
                    self.record_change(name, target, source, formatted)
                }
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => Err(error),
            Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                self.record_diagnostics(&name, &source, diagnostics)
            }
        }
    }

    fn record_unreadable(&mut self, name: String, error: LoadError) -> Result<(), CompilerError> {
        let request = self.request;
        self.failed = true;
        if !self.json {
            self.output
                .stderr()
                .push_format(format_args!("error: {}\n", error.message))?;
        }
        let code = error.code;
        let message = request.copy_prepaid_text(&error.message)?;
        error.retire_with_request(request)?;
        self.problems.push(
            request,
            Problem::Failure {
                code,
                error: message,
                file: name,
            },
        )
    }

    fn record_change(
        &mut self,
        name: String,
        target: PathBuf,
        source: String,
        formatted: String,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        let old_path = project::copy_path_with_request(request, &target)?;
        self.changes.push(
            request,
            CommitChange {
                old_path,
                new_path: target,
                original: source.into_bytes(),
                source: formatted.into_bytes(),
            },
        )?;
        self.changed.push(request, name)
    }

    fn record_diagnostics(
        &mut self,
        name: &str,
        source: &str,
        diagnostics: Vec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        let request = self.request;
        self.failed = true;
        let prepared = wizc::diagnostics::Source::new_with_request(request, name, source)?;
        charge_scalar_collection_retirement_walk(
            request,
            u64::from(!diagnostics.is_empty()),
            diagnostics.len(),
        )?;
        for diagnostic in diagnostics {
            if !self.json {
                prepared.render_into(&diagnostic, self.output.stdout())?;
                self.output.stdout().push_str("\n\n")?;
            }
            let Diagnostic {
                code,
                severity,
                span,
                message,
                labels,
                fixits,
            } = diagnostic;
            let file = request.copy_prepaid_text(name)?;
            self.problems.push(
                request,
                Problem::Diagnostic {
                    code,
                    file,
                    fixits,
                    labels,
                    message,
                    severity,
                    span,
                },
            )?;
        }
        prepared.retire()?;
        for text in [source, name] {
            charge_owned_text_retirement_walk(request, text)?;
        }
        request.work(1)
    }

    fn finish(mut self, check_only: bool) -> Result<FormatPlan, CompilerError> {
        if self.json {
            self.render_json(check_only)?;
        } else {
            self.render_human(check_only)?;
        }
        Ok(FormatPlan {
            changes: self.changes.items,
            output: self.output.finish()?,
            failed: self.failed,
        })
    }

    fn render_json(&mut self, check_only: bool) -> Result<(), CompilerError> {
        self.output.stdout().push_json_pretty(&Report {
            applied: !check_only && !self.failed,
            changed: &self.changed.items,
            checked: self.checked,
            problems: &self.problems.items,
        })?;
        self.output.stdout().push_str("\n")
    }

    fn render_human(&mut self, check_only: bool) -> Result<(), CompilerError> {
        let changed = &self.changed.items;
        if check_only || !self.failed {
            for (path, change) in changed.iter().zip(&self.changes.items) {
                self.output.stdout().push_format(format_args!("{path}\n"))?;
                if check_only {
                    write_diff(self.request, self.output.stdout(), change)?;
                }
            }
        }
        if self.failed && !check_only {
            self.output.stderr().push_str("no files were changed\n")
        } else if check_only && !changed.is_empty() {
            self.output.stderr().push_format(format_args!(
                "{} file{} would be reformatted\n",
                changed.len(),
                plural(changed.len())
            ))
        } else if !check_only {
            self.output.stdout().push_format(format_args!(
                "formatted {} of {} file{}\n",
                changed.len(),
                self.checked,
                plural(self.checked)
            ))
        } else {
            Ok(())
        }
    }
}

// How far ahead a hunk looks for a line both texts share before it takes the rest as one hunk.
const RESYNC: usize = 64;

fn write_diff(
    request: &CompilerRequest,
    out: &mut CompilerAnswer<'_>,
    change: &CommitChange,
) -> Result<(), CompilerError> {
    let old = String::from_utf8_lossy(&change.original);
    let new = String::from_utf8_lossy(&change.source);
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let (mut a, mut b) = (0, 0);
    while a < old.len() || b < new.len() {
        request.work(1)?;
        if a < old.len() && b < new.len() && old[a] == new[b] {
            a += 1;
            b += 1;
            continue;
        }
        let (skip_old, skip_new) = (1..=2 * RESYNC)
            .flat_map(|total| (0..=total).map(move |i| (i, total - i)))
            .find(|&(i, j)| {
                i <= RESYNC
                    && j <= RESYNC
                    && a + i < old.len()
                    && b + j < new.len()
                    && old[a + i] == new[b + j]
            })
            .unwrap_or((old.len() - a, new.len() - b));
        out.push_format(format_args!("@@ -{} +{} @@\n", a + 1, b + 1))?;
        for line in &old[a..a + skip_old] {
            out.push_format(format_args!("-{}\n", line.trim_end_matches('\n')))?;
        }
        for line in &new[b..b + skip_new] {
            out.push_format(format_args!("+{}\n", line.trim_end_matches('\n')))?;
        }
        a += skip_old;
        b += skip_new;
    }
    Ok(())
}

/// The level of the package whose directory holds `file`, or the current level outside every package.
fn level_of(request: &CompilerRequest, file: &Path) -> Result<Level, CompilerError> {
    for directory in file.ancestors().skip(1) {
        let directory = if directory.as_os_str().is_empty() {
            Path::new(".")
        } else {
            directory
        };
        let manifest = directory.join(wizc::package::PACKAGE_FILE);
        let shown = manifest.display().to_string();
        match std::fs::read_to_string(&manifest) {
            Ok(text) => {
                return Ok(wizc::package::parse_package_file(request, &shown, &text, true)?.level);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(CompilerError::Load(LoadError {
                    code: "cannot-read",
                    message: format!("cannot read {shown}: {error}"),
                    path: shown,
                }));
            }
        }
    }
    Ok(Level::CURRENT)
}

struct FormatPlan {
    changes: Vec<CommitChange>,
    output: compiler::PreparedOutput,
    failed: bool,
}

pub(super) fn fmt(
    profile: CompilerProfile,
    paths: &[PathBuf],
    check_only: bool,
    json: bool,
) -> ExitCode {
    let format = Format::of(json);
    let request = CompilerRequest::new(profile);
    let plan = match plan_formatting(&request, paths, check_only, json) {
        Ok(plan) => plan,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    if !check_only
        && !plan.failed
        && let Err(error) = commit_changes(&plan.changes)
    {
        return fail(format, error);
    }
    plan.output.print();
    exit_code(!plan.failed && (!check_only || plan.changes.is_empty()))
}

fn plan_formatting(
    request: &CompilerRequest,
    paths: &[PathBuf],
    check_only: bool,
    json: bool,
) -> Result<FormatPlan, CompilerError> {
    let mut run = FormatRun::new(request, json)?;
    let files = project::discover_format_sources_with_request(request, paths)?;
    let files = FormatSource::transfer_collection_with_request(request, files)?;
    let db = wizc::RootDatabase::default();
    for source in files {
        run.format_source(&db, source)?;
    }
    run.finish(check_only)
}
