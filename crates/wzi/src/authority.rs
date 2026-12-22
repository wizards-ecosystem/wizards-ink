use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use wizc::api::{
    AuthorityTransition, FnEffects, RetireWithRequest, Session, TransitionDeclaration,
    TransitionSnapshot,
};
use wizc::compiler_control::{CompilerAnswer, CompilerError, CompilerProfile, CompilerRequest};
use wizc::package::Description;
use wizc::project;

use super::{
    Failure, Format, compiler, console, exit_code, fail, fail_request, open_session,
    open_session_with_request, package, report_diagnostics,
};
use wizhost::console::{WriteFailure, outln};

const CAPABILITY_ROW: &str = "      ";
const TRANSITION_ROW: &str = "  ";

#[derive(clap::Args)]
pub(super) struct Transition {
    file: PathBuf,
    replacement: PathBuf,
    /// One-based declaration-name line
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    before_line: u32,
    /// One-based UTF-16 declaration-name column
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    before_column: u32,
    /// One-based candidate declaration-name line
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    after_line: u32,
    /// One-based UTF-16 candidate declaration-name column
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    after_column: u32,
    /// Emit the complete report as JSON
    #[arg(long)]
    json: bool,
    #[arg(long, help = super::OFFLINE)]
    offline: bool,
}

fn zero_based_at(line: u32, column: u32) -> wizir::span::At {
    wizir::span::At {
        line: line - 1,
        column: column - 1,
    }
}

pub(super) fn authority_transition(transition: &Transition) -> ExitCode {
    let offline = transition.offline;
    let file = transition.file.as_path();
    let replacement = transition.replacement.as_path();
    let json = transition.json;
    let before = zero_based_at(transition.before_line, transition.before_column);
    let after = zero_based_at(transition.after_line, transition.after_column);
    let request = CompilerRequest::new(CompilerProfile::default());
    let format = Format::of(json);
    if file.is_dir() {
        return fail(
            format,
            Failure::Message {
                code: "not-a-source-file",
                message: format!("{} is not a source file", file.display()),
            },
        );
    }
    let prepared = (|| {
        let mut session = open_session_with_request(&request, Some(file), offline)?;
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
            render_transition(&request, output.stdout(), &transition)?;
        }
        transition.retire_with_request(&request)?;
        output.finish()
    })();
    let output = match prepared {
        Ok(output) => output,
        Err(error) => return fail_request(format, &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(format, error);
    }
    console::exit(output.print(), ExitCode::SUCCESS)
}

pub(super) fn capabilities(file: Option<&Path>, json: bool, offline: bool) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = match open_session_with_request(&request, file, offline) {
        Ok(session) => session,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let dependencies = match package::description(&request, file) {
        Ok(dependencies) => dependencies,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let prepared = prepare_capabilities(&request, &session, json, dependencies.as_ref());
    let (output, incomplete) = match prepared {
        Ok(output) => output,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(Format::of(json), error);
    }
    console::exit(output.print(), exit_code(!incomplete))
}

#[derive(serde::Serialize)]
struct WithDependencies<'report> {
    #[serde(flatten)]
    manifest: &'report wizc::authority::Manifest,
    dependencies: &'report Description,
}

pub(super) fn prepare_capabilities(
    request: &CompilerRequest,
    session: &Session,
    json: bool,
    dependencies: Option<&Description>,
) -> Result<(compiler::PreparedOutput, bool), CompilerError> {
    let manifest = wizc::authority::manifest_with_request(session, request)?;
    let incomplete = manifest.unsound.is_some();
    let mut output = compiler::Output::new(request)?;
    if json {
        match dependencies {
            Some(dependencies) => output.stdout().push_json_pretty(&WithDependencies {
                manifest: &manifest,
                dependencies,
            })?,
            None => output.stdout().push_json_pretty(&manifest)?,
        }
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
        for (title, category) in [
            ("calling its public API can:", &manifest.package),
            ("running its tests can:", &manifest.tests),
        ] {
            if !category.declarations.is_empty() || !category.inferred.is_empty() {
                output.stdout().push_str("\n")?;
                render_manifest_category(request, output.stdout(), title, category)?;
            }
        }
        output.stdout().push_str("\n")?;
        output.stdout().push_str(wizc::service::SUSPENSION_NOTE)?;
        output.stdout().push_str("\n")?;
        if let Some(dependencies) = dependencies {
            output.stdout().push_format(format_args!(
                "\nprogram identity {} ({} dependencies)\n",
                dependencies.identity,
                dependencies.packages.len()
            ))?;
        }
    }
    manifest.retire_with_request(request)?;
    Ok((output.finish()?, incomplete))
}

pub(super) fn effects(file: Option<&Path>, json: bool, offline: bool) -> ExitCode {
    let session = match open_session(file, Format::of(json), offline) {
        Ok(session) => session,
        Err(code) => return code,
    };
    let request = super::default_request();
    // The tree still goes out with error diagnostics: `missing-effect` is when it is wanted most.
    let found = match session.diagnostics_with_request(&request) {
        Ok(found) => found,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    let clean = found
        .iter()
        .all(|entry| entry.diagnostic.severity != wizc::diagnostics::Severity::Error);

    let rows = match session.effects_with_request(&request) {
        Ok(rows) => rows,
        Err(error) => return fail_request(Format::of(json), &request, error),
    };
    if let Err(error) = request.try_publish() {
        return fail(Format::of(json), error);
    }
    if json {
        return console::exit(
            outln!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "diagnostics": found,
                    "effects": rows,
                }))
                .expect("effects serialize")
            ),
            exit_code(clean),
        );
    }
    if let Err(error) = report_diagnostics(&session, &found, Format::Human) {
        return fail(Format::Human, error);
    }
    console::exit(print_effect_tree(&rows), exit_code(clean))
}

fn print_effect_tree(rows: &[FnEffects]) -> Result<(), WriteFailure> {
    let mut current = "";
    for row in rows {
        if row.module != current {
            current = &row.module;
            outln!("{current}")?;
        }
        outln!("  {}: inferred: {}", row.function, inferred_summary(row))?;
        for sources in row
            .sources
            .chunk_by(|left, right| left.entering == right.entering)
        {
            let said: Vec<String> = sources.iter().map(ToString::to_string).collect();
            outln!("    {}: {}", sources[0].entering, said.join("; "))?;
        }
    }
    if rows.is_empty() {
        outln!("no functions")?;
    }
    Ok(())
}

fn render_transition(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
    transition: &AuthorityTransition,
) -> Result<(), CompilerError> {
    output.push_format(format_args!(
        "Authority transition for {} at base revision {} (candidate not published)\n",
        transition.source_pair.file, transition.source_pair.base_revision
    ))?;
    output.push_format(format_args!(
        "Assessment: {:?}; public authority-bound compatibility: {}\nInferred authority exercise: {:?}; effective authority bound: {:?}\n",
        transition.overall,
        transition.public_compatibility,
        transition.exercise.change,
        transition.ceiling.change
    ))?;
    output.push_format(format_args!(
        "Entry: {}; declaration byte offsets: {} -> {}; replacement: {} bytes\n",
        transition.source_pair.entry,
        transition.source_pair.before_offset,
        transition.source_pair.after_offset,
        transition.source_pair.replacement.len()
    ))?;
    for source in &transition.source_pair.context {
        request.work(1)?;
        output.push_format(format_args!(
            "  Context {}: {}; revision {:?}; {} bytes\n",
            source.module,
            source.file,
            source.revision,
            source.source.len()
        ))?;
    }
    if let Some(reason) = &transition.reason {
        output.push_format(format_args!("Unassessed: {reason}\n"))?;
    }
    for (label, snapshot) in [
        ("Before", &transition.before),
        ("Candidate", &transition.after),
    ] {
        request.work(1)?;
        render_transition_snapshot(request, output, label, snapshot)?;
    }
    render_transition_comparisons(request, output, transition)?;
    output.push_str("\n")?;
    output.push_str(wizc::service::SUSPENSION_NOTE)?;
    output.push_str("\nThis compares admitted authority and capture facts; it is not a signature, behavior or package certificate.\n")
}

/// The opaque-native bindings a category's declarations reach, which a report lists as full-authority-equivalent.
fn opaque_reaches<'category>(
    request: &CompilerRequest,
    category: &'category wizc::authority::ManifestCategory,
) -> Result<Vec<&'category str>, CompilerError> {
    let mut opaque: Vec<&str> = Vec::new();
    for row in &category.declarations {
        for fact in &row.callable.evidence {
            request.work(1)?;
            if fact.class == wizir::foreign::evidence::EvidenceClass::OpaqueNative.name()
                && !opaque.contains(&fact.via.as_str())
            {
                opaque.push(&fact.via);
            }
        }
    }
    opaque.sort_unstable();
    Ok(opaque)
}

fn render_manifest_category(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
    title: &str,
    category: &wizc::authority::ManifestCategory,
) -> Result<(), CompilerError> {
    output.push_format(format_args!("{title}\n  inferred requirements:\n"))?;
    let opaque = opaque_reaches(request, category)?;
    if category.inferred.is_empty() && opaque.is_empty() {
        output.push_str("    nothing: no compiler-reported authority\n")?;
    }
    if !opaque.is_empty() {
        output.push_str("    opaque-native (full-authority equivalent)\n")?;
        for via in &opaque {
            output.push_format(format_args!("      via {via}\n"))?;
        }
    }
    for row in &category.inferred {
        request.work(1)?;
        let flag = if row.full_authority {
            " (full-authority equivalent)"
        } else if row.ambient {
            " (red flag: reaches the host without a capability)"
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
        render_manifest_row(
            request,
            output,
            CAPABILITY_ROW,
            "Inferred authority",
            &facts.inferred,
        )?;
        match &facts.declared {
            Some(declared) => render_manifest_row(
                request,
                output,
                CAPABILITY_ROW,
                "Declared authority",
                declared,
            )?,
            None => output.push_str("      Declared authority: not declared\n")?,
        }
        render_manifest_row(
            request,
            output,
            CAPABILITY_ROW,
            "Reserved headroom",
            &facts.reserved,
        )?;
        render_manifest_row(request, output, CAPABILITY_ROW, "Behavior", &facts.behavior)?;
        render_evidence(request, output, &facts.evidence)?;
        for origin in &facts.origins {
            request.work(1)?;
            output.push_format(format_args!(
                "      Origin: {}.{} ({})\n",
                origin.module, origin.effect, origin.provenance
            ))?;
        }
        render_manifest_row(request, output, CAPABILITY_ROW, "Forwards", &facts.forwards)?;
        render_manifest_row(
            request,
            output,
            CAPABILITY_ROW,
            "Cleanup forwards",
            &facts.cleanup_forwards,
        )?;
    }
    Ok(())
}

fn inferred_summary(row: &FnEffects) -> String {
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
        let _ = write!(shown, " + whatever {} does", row.forwards.join(", "));
    }
    if !row.cleanup_forwards.is_empty() {
        let _ = write!(
            shown,
            " + whatever cleanup of {} does",
            row.cleanup_forwards.join(", ")
        );
    }
    if let Some(declared) = &row.declared {
        let ceiling = if declared.is_empty() {
            "authority-free".to_string()
        } else {
            declared.join(", ")
        };
        let _ = write!(shown, " (declared ceiling: {ceiling})");
    }
    if !row.reserved.is_empty() {
        let _ = write!(shown, " (reserves {})", row.reserved.join(", "));
    }
    if row.fip {
        shown.push_str(" (fip)");
    }
    shown
}

fn render_transition_snapshot(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
    label: &str,
    snapshot: &TransitionSnapshot,
) -> Result<(), CompilerError> {
    output.push_format(format_args!(
        "{label}: {:?}; inference complete: {}\n",
        snapshot.outcome, snapshot.inference_complete
    ))?;
    if let Some(declaration) = &snapshot.declaration {
        render_transition_declaration(request, output, declaration)?;
    }
    for diagnostic in &snapshot.diagnostics {
        request.work(1)?;
        output.push_format(format_args!(
            "  {}:{}:{} {:?} [{}]: {}\n",
            diagnostic.file,
            diagnostic.start.line + 1,
            diagnostic.start.column + 1,
            diagnostic.diagnostic.severity,
            diagnostic.diagnostic.code,
            diagnostic.diagnostic.message
        ))?;
    }
    Ok(())
}

fn render_transition_comparisons(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
    transition: &AuthorityTransition,
) -> Result<(), CompilerError> {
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
        output.push_format(format_args!("{label} comparison complete: {complete}\n"))?;
        render_transition_atoms(request, output, "Added", added)?;
        render_transition_atoms(request, output, "Removed", removed)?;
    }
    for (label, delta) in [
        ("Callback forwarding", &transition.forwarding),
        ("Generic cleanup", &transition.cleanup),
        ("Nonescaping fn parameters", &transition.nonescaping),
    ] {
        output.push_format(format_args!(
            "{label}: comparison complete {}; added {:?}; removed {:?} (zero-based positions)\n",
            delta.complete, delta.added, delta.removed
        ))?;
    }
    output.push_format(format_args!(
        "Behavior comparison complete: {}\n",
        transition.behavior.complete
    ))?;
    render_manifest_row(
        request,
        output,
        TRANSITION_ROW,
        "Added behavior",
        &transition.behavior.added,
    )?;
    render_manifest_row(
        request,
        output,
        TRANSITION_ROW,
        "Removed behavior",
        &transition.behavior.removed,
    )?;
    output.push_format(format_args!(
        "Provenance comparison complete: {}\n",
        transition.provenance.complete
    ))?;
    for (label, origins) in [
        ("Added", &transition.provenance.added),
        ("Removed", &transition.provenance.removed),
    ] {
        for origin in origins {
            request.work(1)?;
            output.push_format(format_args!(
                "  {label} origin: {}.{}; {}\n",
                origin.module, origin.effect, origin.provenance
            ))?;
        }
    }
    Ok(())
}

fn render_evidence(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
    evidence: &[wizc::api::EvidenceFact],
) -> Result<(), CompilerError> {
    output.push_str("      Evidence: ")?;
    if evidence.is_empty() {
        output.push_str("checked")?;
    }
    for (index, fact) in evidence.iter().enumerate() {
        request.work(1)?;
        if index > 0 {
            output.push_str(", ")?;
        }
        output.push_format(format_args!("{} ({})", fact.class, fact.via))?;
    }
    output.push_str("\n")
}

fn render_manifest_row(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
    indent: &str,
    label: &str,
    values: &[String],
) -> Result<(), CompilerError> {
    output.push_format(format_args!("{indent}{label}: "))?;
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

fn render_transition_declaration(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
    declaration: &TransitionDeclaration,
) -> Result<(), CompilerError> {
    output.push_format(format_args!(
        "  {}.{} at {}:{}:{}\n",
        declaration.module,
        declaration.name,
        declaration.declared_at.file,
        declaration.declared_at.start.line + 1,
        declaration.declared_at.start.column + 1
    ))?;
    render_manifest_row(
        request,
        output,
        TRANSITION_ROW,
        "Inferred authority",
        &declaration.callable.inferred,
    )?;
    if let Some(declared) = &declaration.callable.declared {
        render_manifest_row(
            request,
            output,
            TRANSITION_ROW,
            "Declared authority",
            declared,
        )?;
    } else {
        output.push_str("  Declared authority: absent (effective bound is inferred)\n")?;
    }
    render_manifest_row(
        request,
        output,
        TRANSITION_ROW,
        "Reserved headroom",
        &declaration.callable.reserved,
    )?;
    render_transition_atoms(
        request,
        output,
        "Ground nominal authority",
        &declaration.ground,
    )?;
    render_transition_atoms(
        request,
        output,
        "Effective nominal bound",
        &declaration.effective_bound,
    )?;
    output.push_format(format_args!(
        "  Unknown callable facts: {}; nonescaping fn parameter positions (zero-based): {:?}\n",
        declaration.callable.unknown, declaration.nonescaping_positions
    ))?;
    render_manifest_row(
        request,
        output,
        TRANSITION_ROW,
        "Behavior",
        &declaration.callable.behavior,
    )?;
    render_manifest_row(
        request,
        output,
        TRANSITION_ROW,
        "Forwarded parameters",
        &declaration.callable.forwards,
    )?;
    render_manifest_row(
        request,
        output,
        TRANSITION_ROW,
        "Cleanup type parameters",
        &declaration.callable.cleanup_forwards,
    )?;
    for origin in &declaration.callable.origins {
        request.work(1)?;
        output.push_format(format_args!(
            "  Origin: {}.{}; {}\n",
            origin.module, origin.effect, origin.provenance
        ))?;
    }
    Ok(())
}

fn render_transition_atoms(
    request: &CompilerRequest,
    output: &mut CompilerAnswer<'_>,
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
