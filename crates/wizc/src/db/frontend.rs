use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};
use crate::lower::{self, Lowered};
use crate::project::{AnalysisIdentity, ModuleData};
use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser::{self, Parsed};

use super::accounting::{CompletedPhase, PhaseDependencies, PhaseKey, PhaseValue, SourceHandle};
use super::operation;
use super::phase::{self, PhaseMeter};
use super::{Db, ModuleFile, SourceFile};

/// The reads make the input a dependency of the calling query even when the
/// operation already knows its handle.
fn source_key(db: &dyn Db, file: SourceFile) -> SourceHandle {
    let (path, text) = (file.path(db), file.text(db));
    if let Some(source) = operation::outcome(db, operation::cached_source(db, file)) {
        return source;
    }
    let active = operation::context(db);
    let admitted = operation::outcome(db, active.request.admitted_source(path, text));
    let source = operation::outcome(
        db,
        active.bound.store().retain_source(
            active.request.control(),
            active.bound.root(),
            &admitted.file,
            &admitted.text,
        ),
    );
    operation::outcome(db, operation::cache_source(db, file, source));
    source
}

/// The view's reads make the module a dependency of the calling query, as in
/// `source_key`.
fn module_key(db: &dyn Db, module: ModuleFile) -> PhaseKey {
    let active = operation::context(db);
    let view = operation::outcome(db, super::input::module_view(&active.request, db, module));
    let (handle, source) = match operation::outcome(db, operation::cached_module(db, module)) {
        Some(known) => known,
        None => {
            let admitted = operation::outcome(
                db,
                active
                    .request
                    .admitted_module(view.path, view.text, view.name, view.is_prelude),
            );
            let (handle, source) = operation::outcome(
                db,
                operation::retain_admitted_module(
                    active.bound.store(),
                    active.request.control(),
                    active.bound.root(),
                    &admitted,
                ),
            );
            operation::outcome(db, operation::cache_module(db, module, handle, source));
            (handle, source)
        }
    };
    PhaseKey::Analyze {
        module: handle,
        source,
    }
}

pub(super) fn lex(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    phase::get_or_memo(db, PhaseKey::Lex(source_key(db, file)), || {
        lex_memo(db, file)
    })
}

pub(super) fn parse(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    phase::get_or_memo(db, PhaseKey::Parse(source_key(db, file)), || {
        parse_memo(db, file)
    })
}

pub(super) fn lower(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    phase::get_or_memo(db, PhaseKey::Lower(source_key(db, file)), || {
        lower_memo(db, file)
    })
}

pub(super) fn analyze(db: &dyn Db, module: ModuleFile) -> Arc<CompletedPhase> {
    phase::get_or_memo(db, module_key(db, module), || analyze_memo(db, module))
}

pub(super) fn lexed(node: &CompletedPhase) -> &Arc<Lexed> {
    match &node.value {
        PhaseValue::Lex(value) => value,
        _ => unreachable!("lexical query returned another phase"),
    }
}

pub(super) fn parsed(node: &CompletedPhase) -> &Arc<Parsed> {
    match &node.value {
        PhaseValue::Parse(value) => value,
        _ => unreachable!("parser query returned another phase"),
    }
}

pub(super) fn lowered(node: &CompletedPhase) -> &Arc<Lowered> {
    match &node.value {
        PhaseValue::Lower(value) => value,
        _ => unreachable!("lowering query returned another phase"),
    }
}

pub(super) fn analyzed(node: &CompletedPhase) -> &Arc<ModuleData> {
    match &node.value {
        PhaseValue::Analyze(value) => value,
        _ => unreachable!("analysis query returned another phase"),
    }
}

#[salsa::tracked(returns(clone), no_eq)]
fn lex_memo(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    db.query_counters().lex.fetch_add(1, Ordering::Relaxed);
    let key = PhaseKey::Lex(source_key(db, file));
    if let Some(node) = phase::retained(db, &key) {
        node
    } else {
        let meter = operation::outcome(db, PhaseMeter::begin(db, key));
        let value = operation::outcome(db, lexer::lex_with_meter(file.text(db), &meter));
        operation::outcome(
            db,
            meter.finish(PhaseValue::Lex(Arc::new(value)), PhaseDependencies::Lex),
        )
    }
}

#[salsa::tracked(returns(clone), no_eq)]
fn parse_memo(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    db.query_counters().parse.fetch_add(1, Ordering::Relaxed);
    let key = PhaseKey::Parse(source_key(db, file));
    if let Some(node) = phase::retained(db, &key) {
        node
    } else {
        let meter = operation::outcome(db, PhaseMeter::begin(db, key));
        let dependency = lex(db, file);
        let value = operation::outcome(
            db,
            parser::parse_with_meter(file.text(db), lexed(&dependency), &meter),
        );
        operation::outcome(
            db,
            meter.finish(
                PhaseValue::Parse(Arc::new(value)),
                PhaseDependencies::Parse { lex: dependency },
            ),
        )
    }
}

#[salsa::tracked(returns(clone), no_eq)]
fn lower_memo(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    db.query_counters().lower.fetch_add(1, Ordering::Relaxed);
    let key = PhaseKey::Lower(source_key(db, file));
    if let Some(node) = phase::retained(db, &key) {
        node
    } else {
        let meter = operation::outcome(db, PhaseMeter::begin(db, key));
        let lex_dependency = lex(db, file);
        let parse_dependency = parse(db, file);
        let value = operation::outcome(
            db,
            lower::lower_with_meter(
                file.text(db),
                lexed(&lex_dependency),
                &parsed(&parse_dependency).tree,
                &meter,
            ),
        );
        operation::outcome(
            db,
            meter.finish(
                PhaseValue::Lower(Arc::new(value)),
                PhaseDependencies::Lower {
                    lex: lex_dependency,
                    parse: parse_dependency,
                },
            ),
        )
    }
}

#[salsa::tracked(returns(clone), no_eq)]
fn analyze_memo(db: &dyn Db, module: ModuleFile) -> Arc<CompletedPhase> {
    db.query_counters().analyze.fetch_add(1, Ordering::Relaxed);
    let key = module_key(db, module);
    if let Some(node) = phase::retained(db, &key) {
        node
    } else {
        let meter = operation::outcome(db, PhaseMeter::begin(db, key));
        let dependency = lower(db, module.source(db));
        let value = operation::outcome(db, module_value(&meter, key, &dependency));
        operation::outcome(
            db,
            meter.finish(
                PhaseValue::Analyze(Arc::new(value)),
                PhaseDependencies::Analyze { lower: dependency },
            ),
        )
    }
}

fn module_value(
    meter: &PhaseMeter<'_>,
    key: PhaseKey,
    lower: &CompletedPhase,
) -> Result<ModuleData, CompilerError> {
    let PhaseKey::Analyze { module, .. } = key else {
        return Err(meter.stop_error(CompilerError::Invalidated));
    };
    let PhaseDependencies::Lower { lex, parse } = &lower.dependencies else {
        return Err(meter.stop_error(CompilerError::Invalidated));
    };
    meter.work(1)?;
    meter.nodes(2)?;
    meter.storage(9 * LOGICAL_SLOT_BYTES)?;
    let texts = meter.resolve_module(module)?;
    let name = meter.copy_text(&texts.name)?;
    let path = meter.copy_text(&texts.path)?;
    let source = meter.copy_text(&texts.text)?;
    meter.poll()?;
    Ok(ModuleData::from_analysis(
        name,
        path,
        source,
        AnalysisIdentity::new(
            texts.name,
            texts.path,
            texts.text,
            Arc::clone(lexed(lex)),
            Arc::clone(parsed(parse)),
            Arc::clone(lowered(lower)),
        ),
        texts.is_prelude,
    ))
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod analyze_tests;
