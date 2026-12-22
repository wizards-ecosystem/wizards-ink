use std::path::PathBuf;
use std::sync::Arc;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{
    retire_aggregate_owner, retire_collection, retire_text,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{Diagnostic, retire_diagnostic};
use crate::project::{FormatSource, FormatSourceFile, LoadError, charge_path_retirement_walk};

use super::rename::retire_workspace_change;
use super::{
    CallableFacts, CaptureOrigin, Definition, EvidenceFact, FileDiagnostic, Fit, FnEffects, HoleAt,
    HoleContext, Hover, Location, RenameFailure, Symbol, WorkspaceChange,
};

/// Controlled retirement for compiler-owned query values before publication.
#[doc(hidden)]
pub trait RetireWithRequest {
    /// Consumes a temporary query value through the request that created it.
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError>;
}

impl RetireWithRequest for Box<super::AuthorityTransition> {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        retire_aggregate_owner(request.control())?;
        (*self).retire_with_request(request)
    }
}

impl RetireWithRequest for super::AuthorityTransition {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let meter = request.control();
        let result = (|| {
            retire_aggregate_owner(meter)?;
            retire_aggregate_owner(meter)?;
            retire_text(meter, &self.source_pair.entry)?;
            retire_text(meter, &self.source_pair.file)?;
            retire_text(meter, &self.source_pair.replacement)?;
            retire_collection(
                meter,
                self.source_pair.context.iter(),
                !self.source_pair.context.is_empty(),
                |budget, source| {
                    retire_aggregate_owner(budget)?;
                    retire_text(budget, &source.module)?;
                    retire_text(budget, &source.file)?;
                    retire_text(budget, &source.source)
                },
            )?;
            retire_aggregate_owner(meter)?;
            for snapshot in [&self.before, &self.after] {
                retire_aggregate_owner(meter)?;
                retire_collection(
                    meter,
                    snapshot.diagnostics.iter(),
                    !snapshot.diagnostics.is_empty(),
                    retire_file_diagnostic,
                )?;
                if let Some(declaration) = &snapshot.declaration {
                    retire_aggregate_owner(meter)?;
                    retire_text(meter, &declaration.module)?;
                    retire_text(meter, &declaration.name)?;
                    retire_location(meter, &declaration.declared_at)?;
                    retire_callable(meter, &declaration.callable)?;
                    retire_nominal_collection(meter, &declaration.ground)?;
                    retire_nominal_collection(meter, &declaration.effective_bound)?;
                    retire_positions(meter, &declaration.forwarding_positions)?;
                    retire_positions(meter, &declaration.cleanup_positions)?;
                    retire_positions(meter, &declaration.nonescaping_positions)?;
                }
            }
            for (added, removed) in [
                (&self.exercise.added, &self.exercise.removed),
                (&self.ceiling.added, &self.ceiling.removed),
            ] {
                retire_aggregate_owner(meter)?;
                retire_nominal_collection(meter, added)?;
                retire_nominal_collection(meter, removed)?;
            }
            for delta in [&self.forwarding, &self.cleanup, &self.nonescaping] {
                retire_aggregate_owner(meter)?;
                retire_positions(meter, &delta.added)?;
                retire_positions(meter, &delta.removed)?;
            }
            retire_aggregate_owner(meter)?;
            retire_text_collection(meter, &self.behavior.added)?;
            retire_text_collection(meter, &self.behavior.removed)?;
            retire_aggregate_owner(meter)?;
            for origins in [&self.provenance.added, &self.provenance.removed] {
                retire_collection(
                    meter,
                    origins.iter(),
                    !origins.is_empty(),
                    retire_capture_origin,
                )?;
            }
            meter.poll()
        })();
        drop(self);
        result
    }
}

impl RetireWithRequest for crate::authority::Manifest {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let meter = request.control();
        let result = (|| {
            retire_aggregate_owner(meter)?;
            for category in [&self.program, &self.package, &self.tests] {
                retire_aggregate_owner(meter)?;
                retire_collection(
                    meter,
                    category.inferred.iter(),
                    !category.inferred.is_empty(),
                    |budget, row| {
                        retire_aggregate_owner(budget)?;
                        retire_text(budget, &row.effect)?;
                        retire_text_collection(budget, &row.reached_by)
                    },
                )?;
                retire_collection(
                    meter,
                    category.declarations.iter(),
                    !category.declarations.is_empty(),
                    |budget, row| {
                        retire_aggregate_owner(budget)?;
                        retire_text(budget, &row.module)?;
                        retire_text(budget, &row.name)?;
                        retire_location(budget, &row.declared_at)?;
                        retire_callable(budget, &row.callable)
                    },
                )?;
            }
            if let Some(reason) = &self.unsound {
                retire_text(meter, reason)?;
            }
            meter.poll()
        })();
        drop(self);
        result
    }
}

impl RetireWithRequest for String {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_text(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for PathBuf {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = charge_path_retirement_walk(request);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for LoadError {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let meter = request.control();
        let retirement = (|| {
            retire_aggregate_owner(meter)?;
            retire_text(meter, &self.path)?;
            retire_text(meter, &self.message)
        })();
        drop(self);
        retirement
    }
}

impl RetireWithRequest for FormatSource {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let (display, file) = self.into_parts_with_request(request)?;
        display.retire_with_request(request)?;
        match file {
            Ok(file) => file.retire_with_request(request),
            Err(error) => error.retire_with_request(request),
        }
    }
}

impl RetireWithRequest for FormatSourceFile {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let (target, text) = self.into_parts_with_request(request)?;
        target.retire_with_request(request)?;
        text.retire_with_request(request)
    }
}

impl RetireWithRequest for RenameFailure {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let (_, message) = self.into_parts_with_request(request)?;
        let retirement = retire_text(request.control(), &message);
        drop(message);
        retirement
    }
}

impl RetireWithRequest for &'static str {
    fn retire_with_request(self, _request: &CompilerRequest) -> Result<(), CompilerError> {
        Ok(())
    }
}

impl<T> RetireWithRequest for Arc<T> {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = request.poll();
        drop(self);
        retirement?;
        request.poll()
    }
}

impl<T: RetireWithRequest> RetireWithRequest for Option<T> {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        match self {
            Some(value) => value.retire_with_request(request),
            None => request.poll(),
        }
    }
}

impl<T: RetireWithRequest> RetireWithRequest for Vec<T> {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let allocated = !self.is_empty();
        retire_collection(
            request.control(),
            self.into_iter(),
            allocated,
            |_, value| value.retire_with_request(request),
        )
    }
}

impl RetireWithRequest for Diagnostic {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_diagnostic(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for FileDiagnostic {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_file_diagnostic(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for Location {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_location(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for Definition {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_definition(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for Symbol {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_symbol(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for Fit {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_fit(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for Hover {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_hover(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for FnEffects {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_fn_effects(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for HoleAt {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_hole(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for HoleContext {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_hole_context(request.control(), &self);
        drop(self);
        retirement
    }
}

impl RetireWithRequest for super::PrefixTypability {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let meter = request.control();
        let result = (|| {
            retire_aggregate_owner(meter)?;
            if let Some(witness) = &self.witness {
                retire_text(meter, witness)?;
            }
            if let Some(argument) = &self.argument {
                retire_file_diagnostic(meter, &argument.diagnostic)?;
            }
            retire_aggregate_owner(meter)?;
            retire_text(meter, &self.scope.entry)?;
            retire_text(meter, &self.scope.file)?;
            retire_collection(
                meter,
                self.scope.sources.iter(),
                !self.scope.sources.is_empty(),
                |budget, source| {
                    retire_aggregate_owner(budget)?;
                    retire_text(budget, &source.file)
                },
            )?;
            retire_aggregate_owner(meter)?;
            meter.poll()
        })();
        drop(self);
        result
    }
}

impl RetireWithRequest for WorkspaceChange {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let retirement = retire_workspace_change(request.control(), &self);
        drop(self);
        retirement
    }
}

pub(super) fn retire_file_diagnostic(
    budget: &dyn Budget,
    diagnostic: &FileDiagnostic,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &diagnostic.file)?;
    retire_diagnostic(budget, &diagnostic.diagnostic)
}

pub(super) fn retire_definition(
    budget: &dyn Budget,
    definition: &Definition,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &definition.what)?;
    retire_text(budget, &definition.signature)?;
    retire_text(budget, &definition.docs)?;
    if let Some(location) = &definition.at {
        retire_location(budget, location)?;
    }
    budget.poll()
}

pub(super) fn take_hole_expected(
    request: &CompilerRequest,
    mut hole: HoleAt,
) -> Result<String, CompilerError> {
    let meter = request.control();
    retire_aggregate_owner(meter)?;
    retire_location(meter, &hole.at)?;
    retire_text_collection(meter, &hole.allowed_effects)?;
    retire_collection(
        meter,
        hole.in_scope.iter(),
        !hole.in_scope.is_empty(),
        retire_symbol,
    )?;
    retire_collection(meter, hole.fits.iter(), !hole.fits.is_empty(), retire_fit)?;
    meter.poll()?;
    let expected = std::mem::take(&mut hole.expected);
    drop(hole);
    Ok(expected)
}

pub(super) fn take_hole_fits(
    request: &CompilerRequest,
    mut hole: HoleAt,
) -> Result<Vec<Fit>, CompilerError> {
    let meter = request.control();
    retire_aggregate_owner(meter)?;
    retire_location(meter, &hole.at)?;
    retire_text(meter, &hole.expected)?;
    retire_text_collection(meter, &hole.allowed_effects)?;
    retire_collection(
        meter,
        hole.in_scope.iter(),
        !hole.in_scope.is_empty(),
        retire_symbol,
    )?;
    meter.poll()?;
    let fits = std::mem::take(&mut hole.fits);
    drop(hole);
    Ok(fits)
}

pub(super) fn retire_symbol(budget: &dyn Budget, symbol: &Symbol) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &symbol.name)?;
    if let Some(ty) = &symbol.ty {
        retire_text(budget, ty)?;
    }
    retire_text_collection(budget, &symbol.required)?;
    if let Some(callable) = &symbol.callable {
        retire_callable(budget, callable)?;
    }
    if let Some(location) = &symbol.declared_at {
        retire_location(budget, location)?;
    }
    budget.poll()
}

pub(super) fn retire_location(
    budget: &dyn Budget,
    location: &Location,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &location.file)
}

pub(super) fn retire_callable(
    budget: &dyn Budget,
    facts: &CallableFacts,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text_collection(budget, &facts.inferred)?;
    if let Some(declared) = &facts.declared {
        retire_text_collection(budget, declared)?;
    }
    retire_text_collection(budget, &facts.behavior)?;
    retire_collection(
        budget,
        facts.origins.iter(),
        !facts.origins.is_empty(),
        retire_capture_origin,
    )?;
    retire_collection(
        budget,
        facts.sources.iter(),
        !facts.sources.is_empty(),
        retire_effect_source,
    )?;
    retire_text_collection(budget, &facts.reserved)?;
    retire_text_collection(budget, &facts.forwards)?;
    retire_text_collection(budget, &facts.cleanup_forwards)?;
    retire_collection(
        budget,
        facts.evidence.iter(),
        !facts.evidence.is_empty(),
        retire_evidence,
    )?;
    if let Some(row) = &facts.row {
        retire_text(budget, row)?;
    }
    Ok(())
}

pub(super) fn charge_collection_retirement_walk(
    budget: &dyn Budget,
    capacity: u64,
    length: usize,
) -> Result<(), CompilerError> {
    retire_collection(budget, 0..length, capacity != 0, |_, _| Ok(()))
}

pub(super) fn retire_text_collection(
    budget: &dyn Budget,
    values: &[String],
) -> Result<(), CompilerError> {
    retire_collection(
        budget,
        values.iter(),
        !values.is_empty(),
        |budget, value| retire_text(budget, value),
    )
}

fn retire_nominal_collection(
    budget: &dyn Budget,
    atoms: &[super::NominalAuthority],
) -> Result<(), CompilerError> {
    retire_collection(budget, atoms.iter(), !atoms.is_empty(), retire_nominal)
}

fn retire_nominal(
    budget: &dyn Budget,
    atom: &super::NominalAuthority,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &atom.module)?;
    if let Some(file) = &atom.file {
        retire_text(budget, file)?;
    }
    retire_text(budget, &atom.effect)
}

impl RetireWithRequest for super::NominalAuthority {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        retire_nominal(request.control(), &self)
    }
}

fn retire_positions(budget: &dyn Budget, positions: &[u32]) -> Result<(), CompilerError> {
    retire_collection(budget, positions.iter(), !positions.is_empty(), |_, _| {
        Ok(())
    })
}

pub(super) fn retire_evidence(
    budget: &dyn Budget,
    fact: &EvidenceFact,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &fact.class)?;
    retire_text(budget, &fact.via)
}

fn retire_effect_source(
    budget: &dyn Budget,
    source: &super::EffectSourceFact,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    let (super::EnteringFact::Effect(name) | super::EnteringFact::Behavior(name)) =
        &source.entering;
    retire_text(budget, name)?;
    if let Some(name) = &source.name {
        retire_text(budget, name)?;
    }
    if let Some(via) = &source.via {
        retire_text(budget, via)?;
    }
    Ok(())
}

fn retire_capture_origin(budget: &dyn Budget, origin: &CaptureOrigin) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &origin.module)?;
    retire_text(budget, &origin.effect)?;
    retire_text(budget, &origin.provenance)
}

fn retire_fit(budget: &dyn Budget, fit: &Fit) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &fit.text)?;
    retire_text(budget, &fit.ty)?;
    retire_text_collection(budget, &fit.required)?;
    if let Some(callable) = &fit.callable {
        retire_callable(budget, callable)?;
    }
    budget.poll()
}

fn retire_hover(budget: &dyn Budget, hover: &Hover) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &hover.what)?;
    if let Some(ty) = &hover.ty {
        retire_text(budget, ty)?;
    }
    if let Some(callable) = &hover.callable {
        retire_callable(budget, callable)?;
    }
    retire_text(budget, &hover.docs)?;
    if let Some(location) = &hover.span {
        retire_location(budget, location)?;
    }
    budget.poll()
}

fn retire_fn_effects(budget: &dyn Budget, effects: &FnEffects) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_text(budget, &effects.module)?;
    retire_text(budget, &effects.function)?;
    retire_text_collection(budget, &effects.inferred)?;
    if let Some(declared) = &effects.declared {
        retire_text_collection(budget, declared)?;
    }
    retire_text_collection(budget, &effects.behavior)?;
    retire_collection(
        budget,
        effects.origins.iter(),
        !effects.origins.is_empty(),
        retire_capture_origin,
    )?;
    retire_collection(
        budget,
        effects.sources.iter(),
        !effects.sources.is_empty(),
        retire_effect_source,
    )?;
    retire_text_collection(budget, &effects.reserved)?;
    retire_text_collection(budget, &effects.forwards)?;
    retire_text_collection(budget, &effects.cleanup_forwards)?;
    retire_collection(
        budget,
        effects.evidence.iter(),
        !effects.evidence.is_empty(),
        retire_evidence,
    )?;
    budget.poll()
}

fn retire_hole(budget: &dyn Budget, hole: &HoleAt) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_location(budget, &hole.at)?;
    retire_text(budget, &hole.expected)?;
    retire_text_collection(budget, &hole.allowed_effects)?;
    retire_collection(
        budget,
        hole.in_scope.iter(),
        !hole.in_scope.is_empty(),
        retire_symbol,
    )?;
    retire_collection(budget, hole.fits.iter(), !hole.fits.is_empty(), retire_fit)?;
    budget.poll()
}

fn retire_hole_context(budget: &dyn Budget, context: &HoleContext) -> Result<(), CompilerError> {
    retire_aggregate_owner(budget)?;
    retire_hole(budget, &context.hole)?;
    if let Some(enclosing) = &context.enclosing {
        retire_definition(budget, enclosing)?;
    }
    retire_collection(
        budget,
        context.related.iter(),
        !context.related.is_empty(),
        retire_definition,
    )?;
    retire_aggregate_owner(budget)?;
    retire_collection(
        budget,
        context.authority.origins.iter(),
        !context.authority.origins.is_empty(),
        retire_capture_origin,
    )?;
    retire_aggregate_owner(budget)?;
    retire_collection(
        budget,
        context.cleanup.obligations.iter(),
        !context.cleanup.obligations.is_empty(),
        |budget, obligation| {
            retire_aggregate_owner(budget)?;
            retire_text(budget, &obligation.name)?;
            retire_text(budget, &obligation.ty)
        },
    )?;
    retire_aggregate_owner(budget)?;
    retire_collection(
        budget,
        context.ownership.bindings.iter(),
        !context.ownership.bindings.is_empty(),
        |budget, binding| {
            retire_aggregate_owner(budget)?;
            retire_text(budget, &binding.name)?;
            retire_text(budget, &binding.ty)?;
            retire_location(budget, &binding.declared_at)
        },
    )?;
    retire_aggregate_owner(budget)?;
    budget.poll()
}
