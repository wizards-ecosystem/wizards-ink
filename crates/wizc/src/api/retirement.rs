use std::path::PathBuf;
use std::sync::Arc;

use super::rename::retire_workspace_change;
use super::{
    CallableFacts, CaptureOrigin, Definition, FileDiagnostic, Fit, FnEffects, HoleAt, HoleContext,
    Hover, Location, RenameFailure, Symbol, WorkspaceChange,
};
use crate::compiler_control::materialize::{
    Budget, retire_aggregate_owner, retire_collection, retire_text,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::{Diagnostic, retire_diagnostic};
use crate::project::{FormatSource, FormatSourceFile, LoadError, charge_path_retirement_walk};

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
                |meter, source| {
                    retire_aggregate_owner(meter)?;
                    retire_text(meter, &source.module)?;
                    retire_text(meter, &source.file)?;
                    retire_text(meter, &source.source)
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

fn retire_positions(meter: &dyn Budget, positions: &[u32]) -> Result<(), CompilerError> {
    retire_collection(
        meter,
        positions.iter(),
        !positions.is_empty(),
        |_, _| Ok(()),
    )
}

fn retire_nominal_collection(
    meter: &dyn Budget,
    atoms: &[super::NominalAuthority],
) -> Result<(), CompilerError> {
    retire_collection(meter, atoms.iter(), !atoms.is_empty(), |meter, atom| {
        retire_aggregate_owner(meter)?;
        retire_text(meter, &atom.module)?;
        if let Some(file) = &atom.file {
            retire_text(meter, file)?;
        }
        retire_text(meter, &atom.effect)
    })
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
                    |meter, row| {
                        retire_aggregate_owner(meter)?;
                        retire_text(meter, &row.effect)?;
                        retire_text_collection(meter, &row.reached_by)
                    },
                )?;
                retire_collection(
                    meter,
                    category.declarations.iter(),
                    !category.declarations.is_empty(),
                    |meter, row| {
                        retire_aggregate_owner(meter)?;
                        retire_text(meter, &row.module)?;
                        retire_text(meter, &row.name)?;
                        retire_location(meter, &row.declared_at)?;
                        retire_callable(meter, &row.callable)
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
        let has_shell = !self.is_empty();
        retire_collection(
            request.control(),
            self.into_iter(),
            has_shell,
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
                |meter, source| {
                    retire_aggregate_owner(meter)?;
                    retire_text(meter, &source.file)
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
    meter: &dyn Budget,
    diagnostic: &FileDiagnostic,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &diagnostic.file)?;
    retire_diagnostic(meter, &diagnostic.diagnostic)
}

pub(super) fn retire_location(
    meter: &dyn Budget,
    location: &Location,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &location.file)
}

pub(super) fn retire_definition(
    meter: &dyn Budget,
    definition: &Definition,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &definition.what)?;
    retire_text(meter, &definition.signature)?;
    retire_text(meter, &definition.docs)?;
    if let Some(location) = &definition.at {
        retire_location(meter, location)?;
    }
    meter.poll()
}

pub(super) fn retire_symbol(meter: &dyn Budget, symbol: &Symbol) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &symbol.name)?;
    if let Some(ty) = &symbol.ty {
        retire_text(meter, ty)?;
    }
    retire_text_collection(meter, &symbol.required)?;
    if let Some(callable) = &symbol.callable {
        retire_callable(meter, callable)?;
    }
    if let Some(location) = &symbol.declared_at {
        retire_location(meter, location)?;
    }
    meter.poll()
}

fn retire_hover(meter: &dyn Budget, hover: &Hover) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &hover.what)?;
    if let Some(ty) = &hover.ty {
        retire_text(meter, ty)?;
    }
    if let Some(callable) = &hover.callable {
        retire_callable(meter, callable)?;
    }
    retire_text(meter, &hover.docs)?;
    if let Some(location) = &hover.span {
        retire_location(meter, location)?;
    }
    meter.poll()
}

fn retire_fn_effects(meter: &dyn Budget, effects: &FnEffects) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &effects.module)?;
    retire_text(meter, &effects.function)?;
    retire_text_collection(meter, &effects.inferred)?;
    if let Some(declared) = &effects.declared {
        retire_text_collection(meter, declared)?;
    }
    retire_text_collection(meter, &effects.behavior)?;
    retire_collection(
        meter,
        effects.origins.iter(),
        !effects.origins.is_empty(),
        |meter, origin| retire_capture_origin(meter, origin),
    )?;
    retire_text_collection(meter, &effects.reserved)?;
    retire_text_collection(meter, &effects.forwards)?;
    retire_text_collection(meter, &effects.cleanup_forwards)?;
    meter.poll()
}

fn retire_capture_origin(meter: &dyn Budget, origin: &CaptureOrigin) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &origin.module)?;
    retire_text(meter, &origin.effect)?;
    retire_text(meter, &origin.provenance)
}

pub(super) fn retire_callable(
    meter: &dyn Budget,
    facts: &CallableFacts,
) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text_collection(meter, &facts.inferred)?;
    if let Some(declared) = &facts.declared {
        retire_text_collection(meter, declared)?;
    }
    retire_text_collection(meter, &facts.behavior)?;
    retire_collection(
        meter,
        facts.origins.iter(),
        !facts.origins.is_empty(),
        |meter, origin| retire_capture_origin(meter, origin),
    )?;
    retire_text_collection(meter, &facts.reserved)?;
    retire_text_collection(meter, &facts.forwards)?;
    retire_text_collection(meter, &facts.cleanup_forwards)?;
    if let Some(row) = &facts.row {
        retire_text(meter, row)?;
    }
    Ok(())
}

fn retire_fit(meter: &dyn Budget, fit: &Fit) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_text(meter, &fit.text)?;
    retire_text(meter, &fit.ty)?;
    retire_text_collection(meter, &fit.required)?;
    if let Some(callable) = &fit.callable {
        retire_callable(meter, callable)?;
    }
    meter.poll()
}

pub(super) fn retire_hole(meter: &dyn Budget, hole: &HoleAt) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_location(meter, &hole.at)?;
    retire_text(meter, &hole.expected)?;
    retire_text_collection(meter, &hole.allowed_effects)?;
    retire_collection(
        meter,
        hole.in_scope.iter(),
        !hole.in_scope.is_empty(),
        |meter, symbol| retire_symbol(meter, symbol),
    )?;
    retire_collection(
        meter,
        hole.fits.iter(),
        !hole.fits.is_empty(),
        |meter, fit| retire_fit(meter, fit),
    )?;
    meter.poll()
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
        |meter, symbol| retire_symbol(meter, symbol),
    )?;
    retire_collection(
        meter,
        hole.fits.iter(),
        !hole.fits.is_empty(),
        |meter, fit| retire_fit(meter, fit),
    )?;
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
        |meter, symbol| retire_symbol(meter, symbol),
    )?;
    meter.poll()?;
    let fits = std::mem::take(&mut hole.fits);
    drop(hole);
    Ok(fits)
}

fn retire_hole_context(meter: &dyn Budget, context: &HoleContext) -> Result<(), CompilerError> {
    retire_aggregate_owner(meter)?;
    retire_hole(meter, &context.hole)?;
    if let Some(enclosing) = &context.enclosing {
        retire_definition(meter, enclosing)?;
    }
    retire_collection(
        meter,
        context.related.iter(),
        !context.related.is_empty(),
        |meter, definition| retire_definition(meter, definition),
    )?;
    retire_aggregate_owner(meter)?;
    retire_collection(
        meter,
        context.authority.origins.iter(),
        !context.authority.origins.is_empty(),
        retire_capture_origin,
    )?;
    retire_aggregate_owner(meter)?;
    retire_collection(
        meter,
        context.cleanup.obligations.iter(),
        !context.cleanup.obligations.is_empty(),
        |meter, obligation| {
            retire_aggregate_owner(meter)?;
            retire_text(meter, &obligation.name)?;
            retire_text(meter, &obligation.ty)
        },
    )?;
    retire_aggregate_owner(meter)?;
    retire_collection(
        meter,
        context.ownership.bindings.iter(),
        !context.ownership.bindings.is_empty(),
        |meter, binding| {
            retire_aggregate_owner(meter)?;
            retire_text(meter, &binding.name)?;
            retire_text(meter, &binding.ty)?;
            retire_location(meter, &binding.declared_at)
        },
    )?;
    retire_aggregate_owner(meter)?;
    meter.poll()
}

fn retire_text_collection(meter: &dyn Budget, values: &[String]) -> Result<(), CompilerError> {
    retire_collection(meter, values.iter(), !values.is_empty(), |meter, value| {
        retire_text(meter, value)
    })
}

#[cfg(test)]
mod tests;
