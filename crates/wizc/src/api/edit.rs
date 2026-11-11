use std::sync::Arc;

use crate::check::Checked;
use crate::compiler_control::budget::Budget;
use crate::compiler_control::materialize::{text_eq, u64_len};
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use crate::db::{ModuleFile, Program};
use crate::project::{self, ModuleData};
use crate::standard::StandardSource;

use super::{ProgramView, RetainedInputUsage, Session};

#[derive(Debug)]
enum Change {
    Unchanged,
    Edited(Box<Edited>),
    Refreshed(Box<Session>),
}

#[derive(Debug)]
struct Edited {
    index: usize,
    module_file: ModuleFile,
    modules: Vec<ModuleData>,
    checked: Arc<Checked>,
    revision: u64,
    indices: super::positions::ProgramIndices,
    graph: Option<Graph>,
}

/// The program an edit makes when its imports name other standard modules than before.
#[derive(Debug)]
struct Graph {
    files: Vec<ModuleFile>,
    revisions: Vec<u64>,
    index: usize,
    entry: usize,
}

/// A checked edit that publishes only when committed; dropped, its version stays the session's spare.
#[must_use]
#[derive(Debug)]
pub struct PreparedSessionEdit<'session> {
    session: &'session mut Session,
    change: Change,
}

impl PreparedSessionEdit<'_> {
    pub fn view(&self) -> ProgramView<'_> {
        match &self.change {
            Change::Unchanged => self.session.view(),
            Change::Edited(edited) => {
                ProgramView::indexed(&edited.modules, &edited.checked, &edited.indices)
            }
            Change::Refreshed(next) => next.view(),
        }
    }

    pub fn commit(self) {
        match self.change {
            Change::Unchanged => {}
            Change::Edited(edited) => {
                let Edited {
                    index,
                    module_file,
                    modules,
                    checked,
                    revision,
                    indices,
                    graph,
                } = *edited;
                let index = if let Some(graph) = graph {
                    self.session.module_files = graph.files;
                    self.session.revisions = graph.revisions;
                    self.session.entry = graph.entry;
                    graph.index
                } else {
                    self.session.module_files[index] = module_file;
                    index
                };
                self.session.versions.publish();
                self.session.modules = modules;
                self.session.checked = checked;
                self.session.revisions[index] = revision;
                self.session.indices = indices;
            }
            Change::Refreshed(next) => *self.session = *next,
        }
    }

    #[doc(hidden)]
    pub fn retained_input_usage_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<RetainedInputUsage, CompilerError> {
        match &self.change {
            Change::Unchanged | Change::Edited(_) => {
                self.session.retained_input_usage_with_request(request)
            }
            Change::Refreshed(next) => {
                let current = self.session.retained_input_usage_with_request(request)?;
                let next = next.retained_input_usage_with_request(request)?;
                Ok(RetainedInputUsage {
                    module_occurrences: current.module_occurrences.max(next.module_occurrences),
                    text_bytes: current.text_bytes.max(next.text_bytes),
                })
            }
        }
    }

    /// Abandons a service-owned candidate without retaining it as a cache.
    #[doc(hidden)]
    pub fn discard(self) {
        let Self { session, change } = self;
        if matches!(change, Change::Edited(_)) {
            session.versions.discard_spare();
        }
    }
}

impl Session {
    #[doc(hidden)]
    pub fn retained_input_usage_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<RetainedInputUsage, CompilerError> {
        request.poll()?;
        let mut usage = retained_input_usage(request, &self.modules)?;
        if let Some(spare) = self.versions.spare(request.control())? {
            add_retained_input_usage(request, &mut usage, &spare.modules)?;
        }
        request.poll()?;
        Ok(usage)
    }

    /// This session's structural retirement; a caller that will drop the session also charges it.
    #[doc(hidden)]
    pub fn retirement_work_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<u64, CompilerError> {
        request.poll()?;
        let work = session_retirement_work(request, self)?;
        request.poll()?;
        Ok(work)
    }

    #[doc(hidden)]
    pub fn into_modules_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(Vec<ModuleData>, usize), CompilerError> {
        request.poll()?;
        let retirement = session_without_modules_retirement_work(request, &self)?;
        request.work(retirement)?;
        let Self {
            modules,
            checked,
            entry,
            db,
            module_files,
            indices,
            versions,
            revisions,
            complete_project,
            role,
            ..
        } = self;
        drop((
            checked,
            db,
            module_files,
            indices,
            versions,
            revisions,
            complete_project,
            role,
        ));
        request.poll()?;
        Ok((modules, entry))
    }

    /// Checks a candidate without publishing its source, tables, or revision.
    pub fn prepare_edit(
        &mut self,
        file: &str,
        source: &str,
    ) -> Result<Option<PreparedSessionEdit<'_>>, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = self.prepare_edit_with_request(&request, file, source)?;
        request.try_publish()?;
        Ok(prepared)
    }

    /// The candidate's new records stay owned by the request's root until the spare root adopts them.
    pub fn prepare_edit_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: &str,
    ) -> Result<Option<PreparedSessionEdit<'_>>, CompilerError> {
        #[cfg(feature = "stack-profile")]
        crate::stack_profile::sample("query.edit");
        request.poll()?;
        self.indices
            .validate_snapshot(request.control(), &self.modules, &self.checked)?;
        let Some(index) = self.index_of_with_request(request, file)? else {
            return Ok(None);
        };
        let meter = request.control();
        request.work(3)?;
        let published = self
            .modules
            .get(index)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        request.admit_source(&published.path, source)?;
        request.work(1)?;
        if text_eq(meter, &published.source, source)? {
            request.work(1)?;
            return Ok(Some(PreparedSessionEdit {
                session: self,
                change: Change::Unchanged,
            }));
        }
        request.work(1)?;
        // The edited program's answer starts here, as an opened one's does, so its analysis counts with it alone.
        meter.restart_diagnostics();
        let db = self.db.database();
        let module_file = ModuleFile::new(request, db, &published.path, source, &published.name)?;
        let analyzed = request.analyze_for_role(db, module_file, &self.role)?;
        let graph = if project::same_standard_imports(request, published.ast(), analyzed.ast())? {
            None
        } else {
            Some(self.graph_after_edit(request, index, module_file, &analyzed)?)
        };
        let program = if let Some(graph) = &graph {
            Program::in_packages(
                request,
                db,
                &graph.files,
                graph.entry,
                self.packages.as_ref(),
            )?
        } else {
            self.program_with_file(request, index, module_file)?
        };
        request.work(1)?;
        let previous = self.versions.published(meter)?;
        let reusable = graph.is_none().then_some(&*previous);
        let (pair, version) =
            request.checked_program_reusing_for_role(db, program, &self.role, reusable)?;
        request.work(1)?;
        let modules = project::copy_modules(request, &pair.modules)?;
        meter.charge_work(1)?;
        meter.charge_storage(crate::compiler_control::LOGICAL_SLOT_BYTES)?;
        let checked = Arc::clone(&pair.checked);
        request.work(1)?;
        let revision = self
            .revisions
            .get(index)
            .copied()
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?
            .checked_add(1)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        request.nodes(1)?;
        request.work(1)?;
        let indices = super::positions::ProgramIndices::new(
            request.control(),
            &modules,
            &self.indices.values,
            &checked,
        )?;
        self.indices.prepare_retirement(meter)?;
        indices.prepare_retirement(meter)?;
        let publication = edited_publication_work(request, self, &modules)?;
        request.work(publication)?;
        if let Some(graph) = &graph {
            let old = add_work(
                request,
                scalar_vec_retirement_work(request, &self.module_files)?,
                scalar_vec_retirement_work(request, &self.revisions)?,
            )?;
            let new = add_work(
                request,
                scalar_vec_retirement_work(request, &graph.files)?,
                scalar_vec_retirement_work(request, &graph.revisions)?,
            )?;
            request.work(old.max(new))?;
        }
        self.versions.stage(meter, db, version)?;
        Ok(Some(PreparedSessionEdit {
            session: self,
            change: Change::Edited(Box::new(Edited {
                index,
                module_file,
                modules,
                checked,
                revision,
                indices,
                graph,
            })),
        }))
    }

    /// Prepares a rebuilt graph while retaining the published revision history.
    pub fn prepare_refresh(
        &mut self,
        next: Self,
    ) -> Result<PreparedSessionEdit<'_>, CompilerError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = self.prepare_refresh_with_request(&request, next)?;
        request.try_publish()?;
        Ok(prepared)
    }

    pub fn prepare_refresh_with_request(
        &mut self,
        request: &CompilerRequest,
        mut next: Self,
    ) -> Result<PreparedSessionEdit<'_>, CompilerError> {
        request.poll()?;
        request.work(3)?;
        next.db.with_database(|db| {
            let program = Program::in_packages(
                request,
                db,
                &next.module_files,
                next.entry,
                next.packages.as_ref(),
            )?;
            request.check_program_for_role(db, program, &next.role)
        })?;
        let mut revisions = Vec::new();
        let mut revisions_capacity = 0;
        request.reserve_vec(&mut revisions, &mut revisions_capacity, next.modules.len())?;
        for module in &next.modules {
            request.work(1)?;
            let mut revision = 0;
            for (index, old) in self.modules.iter().enumerate() {
                request.work(1)?;
                if !project::same_file_with_request(request, &old.path, &module.path)? {
                    continue;
                }
                request.work(1)?;
                let previous = self
                    .revisions
                    .get(index)
                    .copied()
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
                let changed = u64::from(!text_eq(request.control(), &old.source, &module.source)?);
                revision = previous
                    .checked_add(changed)
                    .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
                break;
            }
            request.push_vec(&mut revisions, &mut revisions_capacity, revision)?;
        }
        let revisions_retirement = scalar_vec_retirement_work(request, &next.revisions)?;
        request.work(add_work(request, revisions_retirement, 1)?)?;
        next.revisions = revisions;
        request.nodes(1)?;
        request.work(1)?;
        let publication = refreshed_publication_work(request, self, &next)?;
        request.work(publication)?;
        request.poll()?;
        Ok(PreparedSessionEdit {
            session: self,
            change: Change::Refreshed(Box::new(next)),
        })
    }

    /// The loader's rule over the edited source: the program's own modules and the prelude keep
    /// their places, then each standard module any of them imports follows, once.
    fn graph_after_edit(
        &self,
        request: &CompilerRequest,
        edited: usize,
        module_file: ModuleFile,
        analyzed: &ModuleData,
    ) -> Result<Graph, CompilerError> {
        let db = self.db.database();
        let mut files = Vec::new();
        let mut capacity = 0;
        request.reserve_vec(&mut files, &mut capacity, self.modules.len())?;
        let mut revisions = Vec::new();
        let mut revisions_capacity = 0;
        request.reserve_vec(&mut revisions, &mut revisions_capacity, self.modules.len())?;
        let mut imported: Vec<&'static StandardSource> = Vec::new();
        let mut imported_capacity = 0;
        let (mut index, mut entry) = (edited, self.entry);
        for (position, module) in self.modules.iter().enumerate() {
            request.work(1)?;
            if position != edited && module.is_standard() && !module.is_prelude() {
                index -= usize::from(position < edited);
                entry -= usize::from(position < self.entry);
                continue;
            }
            let (file, ast) = if position == edited {
                (module_file, analyzed.ast())
            } else {
                (self.module_files[position], module.ast())
            };
            request.push_vec(&mut files, &mut capacity, file)?;
            request.push_vec(
                &mut revisions,
                &mut revisions_capacity,
                self.revisions[position],
            )?;
            for source in project::standard_imports(request, ast)? {
                request.push_vec(&mut imported, &mut imported_capacity, source)?;
            }
        }
        let mut next = 0;
        while next < imported.len() {
            let source = imported[next];
            request.work(u64_len(request.control(), next + 1)?)?;
            let seen = imported[..next]
                .iter()
                .any(|earlier| std::ptr::eq(*earlier, source));
            next += 1;
            if seen {
                continue;
            }
            let file = ModuleFile::standard(request, db, source)?;
            request.push_vec(&mut files, &mut capacity, file)?;
            request.push_vec(&mut revisions, &mut revisions_capacity, 0)?;
            let module = request.analyze_for_role(db, file, &self.role)?;
            for source in project::standard_imports(request, module.ast())? {
                request.push_vec(&mut imported, &mut imported_capacity, source)?;
            }
        }
        Ok(Graph {
            files,
            revisions,
            index,
            entry,
        })
    }

    fn program_with_file(
        &self,
        request: &CompilerRequest,
        index: usize,
        module_file: ModuleFile,
    ) -> Result<Program, CompilerError> {
        request.work(1)?;
        let mut files = Vec::new();
        let mut capacity = 0;
        request.reserve_vec(&mut files, &mut capacity, self.module_files.len())?;
        for (candidate, &active) in self.module_files.iter().enumerate() {
            request.control().charge_work(1)?;
            let file = if candidate == index {
                module_file
            } else {
                active
            };
            request.push_vec(&mut files, &mut capacity, file)?;
        }
        request.work(1)?;
        Program::in_packages(
            request,
            self.db.database(),
            &files,
            self.entry,
            self.packages.as_ref(),
        )
    }
}

fn retained_input_usage(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<RetainedInputUsage, CompilerError> {
    let mut usage = RetainedInputUsage::default();
    add_retained_input_usage(request, &mut usage, modules)?;
    Ok(usage)
}

fn add_retained_input_usage(
    request: &CompilerRequest,
    usage: &mut RetainedInputUsage,
    modules: &[ModuleData],
) -> Result<(), CompilerError> {
    for module in modules {
        request.work(1)?;
        usage.module_occurrences = usage
            .module_occurrences
            .checked_add(1)
            .ok_or_else(|| request.control().overflow_error())?;
        for text in [&module.name, &module.path, &module.source] {
            request.work(1)?;
            let bytes = u64_len(request.control(), text.len())?;
            usage.text_bytes = usage
                .text_bytes
                .checked_add(bytes)
                .ok_or_else(|| request.control().overflow_error())?;
        }
    }
    Ok(())
}

fn session_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
    session.indices.prepare_retirement(request.control())?;
    request.work(1)?;
    let work = add_work(
        request,
        1,
        module_vec_retirement_work(request, &session.modules)?,
    )?;
    session_fields_retirement_work(request, session, work)
}

fn session_without_modules_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
    session.indices.prepare_retirement(request.control())?;
    request.work(1)?;
    session_fields_retirement_work(request, session, 1)
}

/// The larger of what a commit retires (a module input, the modules, the tables, a revision) and
/// what a dropped candidate retires (those and its index).
fn edited_publication_work(
    request: &CompilerRequest,
    session: &Session,
    candidate_modules: &[ModuleData],
) -> Result<u64, CompilerError> {
    let mut committed = 8;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;
    committed = add_work(
        request,
        committed,
        module_vec_retirement_work(request, &session.modules)?,
    )?;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;
    committed = add_work(request, committed, scalar_retirement_work(request)?)?;

    request.work(1)?;
    let mut abandoned = 2;
    for _ in 0..4 {
        abandoned = add_work(request, abandoned, scalar_retirement_work(request)?)?;
    }
    abandoned = add_work(
        request,
        abandoned,
        module_vec_retirement_work(request, candidate_modules)?,
    )?;
    Ok(committed.max(abandoned))
}

fn add_work(request: &CompilerRequest, left: u64, right: u64) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.control().overflow_error())
}

fn scalar_vec_retirement_work<T>(
    request: &CompilerRequest,
    values: &[T],
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let mut work = 1;
    for _ in values {
        work = add_work(request, work, scalar_retirement_work(request)?)?;
    }
    Ok(work)
}

fn refreshed_publication_work(
    request: &CompilerRequest,
    session: &Session,
    candidate: &Session,
) -> Result<u64, CompilerError> {
    let retired = add_work(request, session.retirement_work_with_request(request)?, 2)?;
    let abandoned = add_work(request, candidate.retirement_work_with_request(request)?, 2)?;
    Ok(retired.max(abandoned))
}

fn module_vec_retirement_work(
    request: &CompilerRequest,
    modules: &[ModuleData],
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let mut work = 1;
    for _ in modules {
        work = add_work(request, work, module_retirement_work(request)?)?;
    }
    Ok(work)
}

fn session_fields_retirement_work(
    request: &CompilerRequest,
    session: &Session,
    mut work: u64,
) -> Result<u64, CompilerError> {
    #[cfg(not(target_family = "wasm"))]
    if let Some(confined) = &session.confined {
        work = add_work(
            request,
            work,
            confined.retirement_work_with_request(request)?,
        )?;
    }
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    work = add_work(
        request,
        work,
        scalar_vec_retirement_work(request, &session.module_files)?,
    )?;
    work = add_work(
        request,
        work,
        active_and_spare_retirement_work(request, session.versions.has_spare())?,
    )?;
    work = add_work(
        request,
        work,
        scalar_vec_retirement_work(request, &session.revisions)?,
    )?;
    work = add_work(request, work, scalar_retirement_work(request)?)?;
    add_work(request, work, role_retirement_work(request)?)
}

fn scalar_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(1)?;
    Ok(1)
}

fn module_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(project::MODULE_DATA_RETIREMENT_WORK)?;
    Ok(project::MODULE_DATA_RETIREMENT_WORK)
}

/// An active owner and an optional spare one, each one scalar.
fn active_and_spare_retirement_work(
    request: &CompilerRequest,
    spare_present: bool,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let active = scalar_retirement_work(request)?;
    let spare = option_handle_retirement_work(request, spare_present)?;
    add_work(request, add_work(request, 1, active)?, spare)
}

fn role_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(3)?;
    Ok(3)
}

fn option_handle_retirement_work(
    request: &CompilerRequest,
    present: bool,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    if present {
        add_work(request, 1, scalar_retirement_work(request)?)
    } else {
        Ok(1)
    }
}

#[cfg(test)]
mod tests;
