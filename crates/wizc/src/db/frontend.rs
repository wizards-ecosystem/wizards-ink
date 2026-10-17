use std::sync::Arc;

use crate::compiler_control::{CompilerError, LOGICAL_SLOT_BYTES};
use crate::lower::{self, Lowered};
use crate::project::{AnalysisIdentity, ModuleData};
use crate::syntax::lexer::{self, Lexed};
use crate::syntax::parser::{self, Parsed};

use super::accounting::{CompletedPhase, PhaseDependencies, PhaseKey, PhaseValue, SourceHandle};
use super::phase::{self, PhaseMeter};
use super::{Db, ModuleFile, SourceFile, operation};

fn source_key(db: &dyn Db, file: SourceFile) -> Result<SourceHandle, CompilerError> {
    operation::seeded_source(db, file)
}

/// The analysis key of `module` and the source it reads.
fn module_key(db: &dyn Db, module: ModuleFile) -> Result<(PhaseKey, SourceFile), CompilerError> {
    let (module, source) = operation::seeded_module(db, module)?;
    Ok((PhaseKey::Analyze { module, source }, SourceFile(source)))
}

pub(super) fn lex(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    let source = source_key(db, file)?;
    phase::phase(db, PhaseKey::Lex(source), |meter| {
        let text = meter.source_text(source)?;
        let value = lexer::lex_with_meter(&text, meter)?;
        Ok((PhaseValue::Lex(Arc::new(value)), PhaseDependencies::Lex))
    })
}

pub(super) fn parse(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    let source = source_key(db, file)?;
    phase::phase(db, PhaseKey::Parse(source), |meter| {
        let lex = lex(db, file)?;
        let text = meter.source_text(source)?;
        let value = parser::parse_with_meter(&text, lexed(&lex), meter)?;
        Ok((
            PhaseValue::Parse(Arc::new(value)),
            PhaseDependencies::Parse { lex },
        ))
    })
}

pub(super) fn lower(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    let source = source_key(db, file)?;
    phase::phase(db, PhaseKey::Lower(source), |meter| {
        let lex = lex(db, file)?;
        let parse = parse(db, file)?;
        let text = meter.source_text(source)?;
        let value = lower::lower_with_meter(&text, lexed(&lex), &parsed(&parse).tree, meter)?;
        Ok((
            PhaseValue::Lower(Arc::new(value)),
            PhaseDependencies::Lower { lex, parse },
        ))
    })
}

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
    let standard = match texts.is_standard {
        true => match crate::standard::named(meter, &texts.name)? {
            Some(standard) => Some(standard),
            None => return Err(meter.stop_error(CompilerError::Invalidated)),
        },
        false => None,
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

#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
mod analyze_tests;
