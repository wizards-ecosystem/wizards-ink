use std::path::Path;
use std::process::ExitCode;

use wizc::api::{RetireWithRequest, Session};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::project;

use super::{
    Format, compiler, fail, fail_request, open_session, open_session_with_request, queries,
    report_diagnostics,
};

pub(super) fn authority_transition(
    file: &Path,
    replacement: &Path,
    before: wizc::api::At,
    after: wizc::api::At,
    json: bool,
) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    let format = Format::of(json);
    let result = (|| {
        let mut session = open_session_with_request(&request, Some(file))?;
        let file = project::module_path_text_with_request(&request, file)?;
        let revision = session
            .revision_with_request(&request, file)?
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        let source = project::read_source_with_request(&request, replacement)?;
        let transition = session.authority_transition_utf16_with_request(
            &request, file, &source, revision, before, after,
        )?;
        source.retire_with_request(&request)?;
        let mut output = compiler::Output::new(&request)?;
        if json {
            output.stdout().push_json_pretty(&transition)?;
            output.stdout().push_str("\n")?;
        } else {
            output.stdout().push_format(format_args!(
                "Authority transition for {} at base revision {} (candidate not published)\n",
                transition.source_pair.file, transition.source_pair.base_revision
            ))?;
            output.stdout().push_format(format_args!("Assessment: {:?}; public authority-bound compatibility: {:?}\nInferred authority exercise: {:?}; effective authority bound: {:?}\n",transition.overall,transition.public_compatibility,transition.exercise.change,transition.ceiling.change))?;
            output.stdout().push_format(format_args!(
                "Entry: {}; declaration byte offsets: {} -> {}; replacement: {} bytes\nProfile: accounting version {}; limits {:?}\n",
                transition.source_pair.entry, transition.source_pair.before_offset,
                transition.source_pair.after_offset, transition.source_pair.replacement.len(),
                transition.profile.accounting_version, transition.profile.limits
            ))?;
            for source in &transition.source_pair.context {
                request.work(1)?;
                output.stdout().push_format(format_args!(
                    "  Context {}: {}; revision {:?}; {} bytes\n",
                    source.module,
                    source.file,
                    source.revision,
                    source.source.len()
                ))?;
            }
            if let Some(reason) = transition.reason {
                output
                    .stdout()
                    .push_format(format_args!("Unassessed: {reason}\n"))?;
            }
            for (label, snapshot) in [
                ("Before", &transition.before),
                ("Candidate", &transition.after),
            ] {
                request.work(1)?;
                output.stdout().push_format(format_args!(
                    "{label}: {:?}; inference complete: {}\n",
                    snapshot.outcome, snapshot.inference_complete
                ))?;
                if let Some(declaration) = &snapshot.declaration {
                    output.stdout().push_format(format_args!(
                        "  {}.{} at {}:{}:{}\n",
                        declaration.module,
                        declaration.name,
                        declaration.declared_at.file,
                        declaration.declared_at.start.line + 1,
                        declaration.declared_at.start.column + 1
                    ))?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Inferred authority",
                        &declaration.callable.inferred,
                    )?;
                    if let Some(declared) = &declaration.callable.declared {
                        render_manifest_row(
                            &request,
                            output.stdout(),
                            "Declared authority",
                            declared,
                        )?;
                    } else {
                        output.stdout().push_str(
                            "  Declared authority: absent (effective bound is inferred)\n",
                        )?;
                    }
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Reserved headroom",
                        &declaration.callable.reserved,
                    )?;
                    render_transition_atoms(
                        &request,
                        output.stdout(),
                        "Ground nominal authority",
                        &declaration.ground,
                    )?;
                    render_transition_atoms(
                        &request,
                        output.stdout(),
                        "Effective nominal bound",
                        &declaration.effective_bound,
                    )?;
                    output.stdout().push_format(format_args!(
                        "  Unknown callable facts: {}; nonescaping fn parameter positions (zero-based): {:?}\n",
                        declaration.callable.unknown, declaration.nonescaping_positions
                    ))?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Behavior",
                        &declaration.callable.behavior,
                    )?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Forwarded parameters",
                        &declaration.callable.forwards,
                    )?;
                    render_manifest_row(
                        &request,
                        output.stdout(),
                        "Cleanup type parameters",
                        &declaration.callable.cleanup_forwards,
                    )?;
                    for origin in &declaration.callable.origins {
                        request.work(1)?;
                        output.stdout().push_format(format_args!(
                            "  Origin: {}.{}; {}\n",
                            origin.module, origin.effect, origin.provenance
                        ))?;
                    }
                }
                for diagnostic in &snapshot.diagnostics {
                    request.work(1)?;
                    output.stdout().push_format(format_args!(
                        "  {}:{}:{} {:?} [{}]: {}\n",
                        diagnostic.file,
                        diagnostic.start.line + 1,
                        diagnostic.start.column + 1,
                        diagnostic.diagnostic.severity,
                        diagnostic.diagnostic.code,
                        diagnostic.diagnostic.message
                    ))?;
                }
            }
            for (label, complete, added, removed) in [
                (
                    "Authority exercise",
                    transition.exercise.complete,
                    &transition.exercise.added,
                    &transition.exercise.removed,
                ),
                (
                    "Effective bound",
                    transition.ceiling.complete,
                    &transition.ceiling.added,
                    &transition.ceiling.removed,
                ),
            ] {
                output
                    .stdout()
                    .push_format(format_args!("{label} comparison complete: {complete}\n"))?;
                render_transition_atoms(&request, output.stdout(), "Added", added)?;
                render_transition_atoms(&request, output.stdout(), "Removed", removed)?;
            }
            for (label, delta) in [
                ("Callback forwarding", &transition.forwarding),
                ("Generic cleanup", &transition.cleanup),
                ("Nonescaping fn parameters", &transition.nonescaping),
            ] {
                output.stdout().push_format(format_args!(
                    "{label}: comparison complete {}; added {:?}; removed {:?} (zero-based positions)\n",
                    delta.complete, delta.added, delta.removed
                ))?;
            }
            output.stdout().push_format(format_args!(
                "Behavior comparison complete: {}\n",
                transition.behavior.complete
            ))?;
            render_manifest_row(
                &request,
                output.stdout(),
                "Added behavior",
                &transition.behavior.added,
            )?;
            render_manifest_row(
                &request,
                output.stdout(),
                "Removed behavior",
                &transition.behavior.removed,
            )?;
            output.stdout().push_format(format_args!(
                "Provenance comparison complete: {}\n",
                transition.provenance.complete
            ))?;
            for (label, origins) in [
                ("Added", &transition.provenance.added),
                ("Removed", &transition.provenance.removed),
            ] {
                for origin in origins {
                    request.work(1)?;
                    output.stdout().push_format(format_args!(
                        "  {label} origin: {}.{}; {}\n",
                        origin.module, origin.effect, origin.provenance
                    ))?;
                }
            }
            output.stdout().push_str("\n")?;
            output.stdout().push_str(queries::SUSPENSION_NOTE)?;
            output.stdout().push_str("\nThis compares admitted authority and capture facts; it is not a signature, behavior or package certificate.\n")?;
        }
        transition.retire_with_request(&request)?;
        output.finish()
    })();
    let output = match result {
        Ok(output) => output,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    output.print();
    ExitCode::SUCCESS
}

fn render_transition_atoms(
    request: &CompilerRequest,
    output: &mut wizc::compiler_control::CompilerAnswer<'_>,
    label: &str,
    atoms: &[wizc::api::NominalAuthority],
) -> Result<(), CompilerError> {
    if atoms.is_empty() {
        return output.push_format(format_args!("  {label}: none observed\n"));
    }
    output.push_format(format_args!("  {label}:\n"))?;
    for atom in atoms {
        request.work(1)?;
        output.push_format(format_args!(
            "    {}.{} ({})\n",
            atom.module,
            atom.effect,
            atom.file.as_deref().unwrap_or("builtin")
        ))?;
    }
    Ok(())
}

pub(super) fn capabilities(file: Option<&Path>, json: bool) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = match open_session_with_request(&request, file) {
        Ok(session) => session,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let (output, incomplete) = match prepare_capabilities(&request, &session, json) {
        Ok(output) => output,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(Format::of(json), error);
    }
    output.print();
    if incomplete {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub(super) fn prepare_capabilities(
    request: &CompilerRequest,
    session: &Session,
    json: bool,
) -> Result<(compiler::PreparedOutput, bool), CompilerError> {
    let manifest = wizc::authority::manifest_with_request(session, request)?;
    let incomplete = manifest.unsound.is_some();
    let mut output = compiler::Output::new(request)?;
    if json {
        output.stdout().push_json_pretty(&manifest)?;
        output.stdout().push_str("\n")?;
    } else {
        if let Some(reason) = &manifest.unsound {
            output.stdout().push_format(format_args!(
                "this manifest may be incomplete: {reason}\n\n"
            ))?;
        }
        render_manifest_category(
            request,
            output.stdout(),
            "running it can:",
            &manifest.program,
        )?;
        output.stdout().push_str("\n")?;
        render_manifest_category(
            request,
            output.stdout(),
            "calling its public API can:",
            &manifest.package,
        )?;
        if !manifest.tests.declarations.is_empty() || !manifest.tests.inferred.is_empty() {
            output.stdout().push_str("\n")?;
            render_manifest_category(
                request,
                output.stdout(),
                "running its tests can:",
                &manifest.tests,
            )?;
        }
        output.stdout().push_str("\n")?;
        output.stdout().push_str(queries::SUSPENSION_NOTE)?;
        output.stdout().push_str("\n")?;
    }
    manifest.retire_with_request(request)?;
    Ok((output.finish()?, incomplete))
}

fn render_manifest_row(
    request: &CompilerRequest,
    output: &mut wizc::compiler_control::CompilerAnswer<'_>,
    label: &str,
    values: &[String],
) -> Result<(), CompilerError> {
    output.push_format(format_args!("      {label}: "))?;
    if values.is_empty() {
        output.push_str("none")?;
    }
    for (index, value) in values.iter().enumerate() {
        request.work(1)?;
        if index > 0 {
            output.push_str(", ")?;
        }
        output.push_str(value)?;
    }
    output.push_str("\n")
}

fn render_manifest_category(
    request: &CompilerRequest,
    output: &mut wizc::compiler_control::CompilerAnswer<'_>,
    title: &str,
    category: &wizc::authority::ManifestCategory,
) -> Result<(), CompilerError> {
    output.push_format(format_args!("{title}\n  inferred requirements:\n"))?;
    if category.inferred.is_empty() {
        output.push_str("    nothing: no compiler-reported authority\n")?;
    }
    for row in &category.inferred {
        request.work(1)?;
        let flag = if row.full_authority {
            " (full-authority equivalent)"
        } else {
            ""
        };
        output.push_format(format_args!("    {}{flag}\n", row.effect))?;
        for name in &row.reached_by {
            request.work(1)?;
            output.push_format(format_args!("      via {name}\n"))?;
        }
    }
    output.push_str("  declarations:\n")?;
    if category.declarations.is_empty() {
        output.push_str("    none\n")?;
    }
    for row in &category.declarations {
        request.work(1)?;
        let at = &row.declared_at;
        output.push_format(format_args!(
            "    {}.{} at {}:{}:{} [{}..{}]\n",
            row.module,
            row.name,
            at.file,
            at.start.line + 1,
            at.start.column + 1,
            at.span.start,
            at.span.end
        ))?;
        let facts = &row.callable;
        if facts.unknown {
            output.push_str("      Callable facts incomplete; inferred authority and behavior are known lower bounds.\n")?;
        }
        render_manifest_row(request, output, "Inferred authority", &facts.inferred)?;
        match &facts.declared {
            Some(declared) => render_manifest_row(request, output, "Declared authority", declared)?,
            None => output.push_str("      Declared authority: not declared\n")?,
        }
        render_manifest_row(request, output, "Reserved headroom", &facts.reserved)?;
        render_manifest_row(request, output, "Behavior", &facts.behavior)?;
        for origin in &facts.origins {
            request.work(1)?;
            output.push_format(format_args!(
                "      Origin: {}.{} ({})\n",
                origin.module, origin.effect, origin.provenance
            ))?;
        }
        render_manifest_row(request, output, "Forwards", &facts.forwards)?;
        render_manifest_row(request, output, "Cleanup forwards", &facts.cleanup_forwards)?;
    }
    Ok(())
}

/// Applies non-overlapping edits back-to-front. `None` if any two overlap.
/// The effect tree: what each function can do, straight from the analysis the
/// compiler already ran. Tools never re-derive what the compiler knows.
pub(super) fn effects(file: Option<&Path>, json: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json)) {
        Ok(session) => session,
        Err(code) => return code,
    };
    // Diagnostics are reported, but the tree still goes out: `missing-effect`
    // is exactly when someone wants to see what the compiler thinks a function
    // does.
    let found = match session.diagnostics() {
        Ok(found) => found,
        Err(error) => return fail(Format::of(json), error),
    };
    let clean = found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error);

    let rows = match session.effects() {
        Ok(rows) => rows,
        Err(error) => return fail(Format::of(json), error),
    };
    if json {
        // Both halves in one object. They used to be the rendered diagnostics
        // printed to stdout and then the JSON after them, so the stream parsed
        // as neither.
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "diagnostics": found,
                "effects": rows,
            }))
            .expect("effects serialize")
        );
        return if clean {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if let Err(error) = report_diagnostics(&session, &found, Format::Human) {
        return fail(Format::Human, error);
    }
    let mut current = String::new();
    for row in &rows {
        if row.module != current {
            current = row.module.clone();
            println!("{current}");
        }
        // An incomplete summary is a lower bound, never a proof of freedom.
        let mut shown = match (row.inferred.is_empty(), row.unknown) {
            (true, false) => "authority-free".to_string(),
            (true, true) => "nothing found yet".to_string(),
            (false, _) => row.inferred.join(", "),
        };
        if row.unknown {
            shown.push_str(" (incomplete: a hole or unresolved call may add more)");
        }
        if !row.forwards.is_empty() {
            shown.push_str(&format!(" + whatever {} does", row.forwards.join(", ")));
        }
        if !row.cleanup_forwards.is_empty() {
            shown.push_str(&format!(
                " + whatever cleanup of {} does",
                row.cleanup_forwards.join(", ")
            ));
        }
        if let Some(declared) = &row.declared {
            let ceiling = if declared.is_empty() {
                "authority-free".to_string()
            } else {
                declared.join(", ")
            };
            shown.push_str(&format!(" (declared ceiling: {ceiling})"));
        }
        if !row.reserved.is_empty() {
            shown.push_str(&format!(" (reserves {})", row.reserved.join(", ")));
        }
        println!("  {}: inferred: {shown}", row.function);
    }
    if rows.is_empty() {
        println!("no functions");
    }
    if clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
