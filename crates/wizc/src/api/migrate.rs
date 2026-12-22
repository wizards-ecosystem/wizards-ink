use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::RootDatabase;
use crate::compiler_control::CompilerRequest;
use crate::diagnostics::Severity;
use crate::fmt::FormatError;
use crate::level::{self, Level};
use crate::project;

use super::{FixError, FixedModule, Fixes, Session};

struct Migrated {
    path: String,
    original: String,
    source: String,
}

impl Session {
    /// Moves the root package from its language level to `to`, the supported level just above it: the edits
    /// are computed on the old level's tokens, every module is checked again at `to`, and the ordinary fixes
    /// and formatting settle there. Dependencies keep their own level and are never written.
    pub fn migrate_with_request(
        self,
        request: &CompilerRequest,
        to: Level,
    ) -> Result<Fixes, FixError> {
        let root = self
            .modules
            .iter()
            .find(|module| module.in_root_package())
            .map(project::ModuleData::level);
        let Some(from) = root.filter(|_| self.complete_project) else {
            return Err(FixError::refused(
                request,
                "no-level-to-migrate",
                format_args!("only a package project names a language level to move from"),
            )?);
        };
        if from.next() != Some(to) {
            return Err(FixError::refused(
                request,
                "no-such-migration",
                format_args!(
                    "the root package is at level `{from}`, and `wzi fix --to` moves it to the supported level just above it, which is {}",
                    from.next()
                        .map_or_else(|| "none".to_string(), |next| format!("`{next}`"))
                ),
            )?);
        }
        refuse_errors(request, &self, from)?;
        let role = self.role.clone();
        let (mut modules, entry) = self.into_modules_with_request(request)?;
        let db = RootDatabase::default();
        let mut migrated = Vec::new();
        for module in &mut modules {
            request.work(1)?;
            if !module.in_root_package() {
                continue;
            }
            let text = moved_source(request, &db, module, from, to)?;
            let mut next = project::analyze_source_with_request(
                request,
                &db,
                &module.name,
                &module.path,
                text.clone(),
                to,
            )?;
            next.package = module.package.take();
            let original = std::mem::replace(module, next);
            migrated.push(Migrated {
                path: original.path,
                original: original.source,
                source: text,
            });
        }
        // The project was clean at `from` and a rule writes only canonical names, so no canonical rename is owed.
        let session = Self::assemble(request, role, modules, entry, false)?;
        refuse_errors(request, &session, to)?;
        let Fixes { changed, withheld } = session.fix_all_with_request(request)?;
        let mut moved = Vec::new();
        for module in migrated {
            request.work(1)?;
            let mut fixed = None;
            for change in &changed {
                if project::same_file_with_request(
                    request,
                    &change.old_path.to_string_lossy(),
                    &module.path,
                )? {
                    fixed = Some(change);
                }
            }
            let (new_path, source) = match fixed {
                Some(change) => (change.new_path.clone(), change.source.clone()),
                None => (PathBuf::from(&module.path), module.source),
            };
            if source == module.original && new_path == Path::new(&module.path) {
                continue;
            }
            moved.push(FixedModule {
                old_path: PathBuf::from(&module.path),
                shown: project::module_path_text_with_request(request, &new_path)?.to_string(),
                new_path,
                original: module.original,
                source,
            });
        }
        Ok(Fixes {
            changed: moved,
            withheld,
        })
    }
}

// The module's text carried to `to` by edits computed on its tokens at `from`, then formatted at `to`.
fn moved_source(
    request: &CompilerRequest,
    db: &RootDatabase,
    module: &project::ModuleData,
    from: Level,
    to: Level,
) -> Result<String, FixError> {
    let edits = level::migration_edits(from, to, &module.lexed, &module.source).map_err(
        |(span, why)| FixError::Refused {
            code: "migration-needs-a-decision",
            message: format!(
                "{}:{}: {why}. Nothing was written.",
                module.path,
                1 + module.source[..span.start as usize].matches('\n').count()
            ),
        },
    )?;
    let Some(text) = crate::diagnostics::apply_with_request(request, &module.source, &edits)?
    else {
        return Err(FixError::refused(
            request,
            "overlapping-fixes",
            format_args!("the migration's edits overlap in {}", module.path),
        )?);
    };
    match crate::fmt::format_file_with_request(request, db, &module.path, &text, to) {
        Ok(formatted) => Ok(formatted),
        Err(FormatError::Diagnostics(_)) => Ok(text),
        Err(FormatError::Compiler(error)) => Err(error.into()),
    }
}

// Every error stops the move, so a person resolves each site at the old level and moves again.
fn refuse_errors(
    request: &CompilerRequest,
    session: &Session,
    level: Level,
) -> Result<(), FixError> {
    let mut sites = String::new();
    for shown in session.diagnostics_with_request(request)? {
        request.work(1)?;
        if shown.diagnostic.severity == Severity::Error {
            let _ = write!(
                sites,
                "\n  {}:{}:{}: error[{}]: {}",
                shown.file,
                shown.start.line + 1,
                shown.start.column + 1,
                shown.diagnostic.code,
                shown.diagnostic.message
            );
        }
    }
    if sites.is_empty() {
        return Ok(());
    }
    Err(FixError::refused(
        request,
        "migration-left-errors",
        format_args!("at level `{level}` the project does not check. Nothing was written.{sites}"),
    )?)
}
