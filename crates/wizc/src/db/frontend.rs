use std::sync::Arc;

use crate::compiler_control::budget::Budget;
use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};
use crate::lower::{self, Lowered};
use crate::project::{AnalysisIdentity, ModuleData};
use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser::{self, Parsed};

use super::accounting::{CompletedPhase, PhaseDependencies, PhaseKey, PhaseValue};
use super::phase::{self, PhaseMeter};
use super::{Db, ModuleFile, SourceFile, operation};

pub(super) fn analyze(
    db: &dyn Db,
    module: ModuleFile,
) -> Result<Arc<CompletedPhase>, CompilerError> {
    let (key, source) = module_key(db, module)?;
    phase::phase(db, key, |meter| {
        let lower = lower(db, source)?;
        let value = module_value(meter, key, &lower)?;
        Ok((
            PhaseValue::Analyze(Arc::new(value)),
            PhaseDependencies::Analyze { lower },
        ))
    })
}

pub(super) fn lower(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    let source = operation::seeded_source(db, file)?;
    phase::phase(db, PhaseKey::Lower(source), |meter| {
        let lex = lex(db, file)?;
        let parse = parse(db, file)?;
        let text = meter.source_text(source)?;
        let (lexed, parsed) = (lexed(&lex), parsed(&parse));
        // An answer shows lowering's diagnostics only when its syntax shows none; otherwise they are a speculation.
        let shown = lexed.diagnostics.is_empty() && parsed.diagnostics.is_empty();
        if !shown {
            meter.enter_speculation();
        }
        let value = lower::lower_with(&text, lexed, &parsed.tree, meter);
        if !shown {
            meter.leave_speculation();
        }
        let value = value?;
        Ok((
            PhaseValue::Lower(Arc::new(value)),
            PhaseDependencies::Lower { lex, parse },
        ))
    })
}

pub(super) fn parse(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    let source = operation::seeded_source(db, file)?;
    phase::phase(db, PhaseKey::Parse(source), |meter| {
        let lex = lex(db, file)?;
        let text = meter.source_text(source)?;
        let value = parser::parse_with(&text, lexed(&lex), meter)?;
        Ok((
            PhaseValue::Parse(Arc::new(value)),
            PhaseDependencies::Parse { lex },
        ))
    })
}

pub(super) fn lex(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    let source = operation::seeded_source(db, file)?;
    phase::phase(db, PhaseKey::Lex(source), |meter| {
        let text = meter.source_text(source)?;
        let value = lexer::lex_with(&text, meter.source_level(source)?, meter)?;
        Ok((PhaseValue::Lex(Arc::new(value)), PhaseDependencies::Lex))
    })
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

/// The analysis key of `module` and the source it reads.
fn module_key(db: &dyn Db, module: ModuleFile) -> Result<(PhaseKey, SourceFile), CompilerError> {
    let (module, source) = operation::seeded_module(db, module)?;
    Ok((PhaseKey::Analyze { module, source }, SourceFile(source)))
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
    let standard = if texts.standard {
        let Some(standard) = crate::standard::named(meter, &texts.name)? else {
            return Err(meter.stop_error(CompilerError::Invalidated));
        };
        Some(standard)
    } else {
        None
    };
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
        standard,
    ))
}
