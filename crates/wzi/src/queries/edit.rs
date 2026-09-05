use super::{OpenProgram, ProgramTarget, Service};
use std::path::PathBuf;

pub(super) enum BufferChange {
    Open { file: String, source: String },
    Edit { file: String, source: String },
    Close { file: String },
}

#[cfg(test)]
#[path = "edit/tests.rs"]
mod tests;

enum Undo {
    Replaced(usize, (String, String)),
    Inserted,
    Removed(usize, (String, String)),
}

struct BufferEdit<'a> {
    buffers: &'a mut Vec<(String, String)>,
    undo: Option<Undo>,
}

impl<'a> BufferEdit<'a> {
    fn new(buffers: &'a mut Vec<(String, String)>, file: &str, source: Option<String>) -> Self {
        let index = buffers
            .iter()
            .position(|(open, _)| wizc::project::same_file(open, file));
        let undo = match (index, source) {
            (Some(index), Some(source)) => {
                let previous = std::mem::replace(&mut buffers[index], (file.to_string(), source));
                Some(Undo::Replaced(index, previous))
            }
            (None, Some(source)) => {
                buffers.push((file.to_string(), source));
                Some(Undo::Inserted)
            }
            (Some(index), None) => Some(Undo::Removed(index, buffers.remove(index))),
            (None, None) => None,
        };
        Self { buffers, undo }
    }

    fn commit(mut self) {
        self.undo = None;
    }
}

impl Drop for BufferEdit<'_> {
    fn drop(&mut self) {
        match self.undo.take() {
            Some(Undo::Replaced(index, previous)) => self.buffers[index] = previous,
            Some(Undo::Inserted) => {
                self.buffers.pop();
            }
            Some(Undo::Removed(index, previous)) => self.buffers.insert(index, previous),
            None => {}
        }
    }
}

impl Service {
    pub(super) fn change_buffer(&mut self, change: BufferChange) -> Result<(), String> {
        self.change_buffer_with(change, |_| Ok(()))
    }

    fn change_buffer_with(
        &mut self,
        change: BufferChange,
        mut admit: impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        let (file, source, opening, closing) = match change {
            BufferChange::Open { file, source } => (file, Some(source), true, false),
            BufferChange::Edit { file, source } => (file, Some(source), false, false),
            BufferChange::Close { file } => (file, None, false, true),
        };
        let affected = if closing {
            self.programs
                .iter()
                .enumerate()
                .filter_map(|(index, program)| {
                    (!program.target.is_document(&file) && program.affects(&file)).then_some(index)
                })
                .collect::<Vec<_>>()
        } else {
            self.affected(&file)
        };
        if !opening && !closing && affected.is_empty() {
            return Err(format!("`{file}` is not open"));
        }
        let needs_anchor = opening
            && (affected.is_empty()
                || (!self
                    .programs
                    .iter()
                    .any(|program| program.target.is_document(&file))
                    && !affected.iter().any(|index| {
                        matches!(self.programs[*index].target, ProgramTarget::Project(_))
                    })));
        let retained: Vec<_> = self
            .programs
            .iter()
            .map(|program| !closing || !program.target.is_document(&file))
            .collect();
        let next_current = if closing {
            retained.iter().filter(|keep| **keep).count().checked_sub(1)
        } else if affected.is_empty() {
            Some(self.programs.len())
        } else {
            self.current
                .filter(|current| affected.contains(current))
                .or_else(|| affected.last().copied())
        };
        self.programs.reserve(usize::from(needs_anchor));
        let Self {
            programs,
            buffers,
            current,
            root,
        } = self;
        let buffer = BufferEdit::new(buffers, &file, source);
        let source = buffer
            .buffers
            .iter()
            .find(|(open, _)| wizc::project::same_file(open, &file))
            .map(|(_, source)| source.as_str());
        let anchor = if needs_anchor {
            let target = if wizc::project::is_virtual_uri(&file) {
                ProgramTarget::Virtual(file.clone())
            } else {
                ProgramTarget::File(PathBuf::from(&file))
            };
            let session = target
                .load_confined(buffer.buffers, root.as_ref())
                .map_err(|error| error.message)?;
            Some(OpenProgram { target, session })
        } else {
            None
        };
        let mut plans = Vec::with_capacity(affected.len());
        for &index in &affected {
            let program = &programs[index];
            let reload = if closing || program.session.source(&file).is_none() {
                true
            } else {
                matches!(program.target, ProgramTarget::File(_))
                    && program.session.local_imports(&file)
                        != program.session.local_imports_after_edit(
                            &file,
                            source.expect("edited buffer exists").to_string(),
                        )
            };
            let next = if reload {
                Some(
                    program
                        .target
                        .load_confined(buffer.buffers, root.as_ref())
                        .map_err(|error| error.message)?,
                )
            } else {
                None
            };
            plans.push((index, next));
        }
        let mut prepared = Vec::with_capacity(plans.len());
        let mut plans = plans.into_iter().peekable();
        for (index, program) in programs.iter_mut().enumerate() {
            if plans.peek().is_some_and(|(next, _)| *next == index) {
                let (_, replacement) = plans.next().expect("planned program");
                admit(index)?;
                let edit = match replacement {
                    Some(next) => program.session.prepare_refresh(next),
                    None => program
                        .session
                        .prepare_edit(&file, source.expect("edited buffer exists").to_string())
                        .ok_or_else(|| format!("`{file}` is no longer open"))?,
                };
                prepared.push(edit);
            }
        }
        for edit in prepared {
            edit.commit();
        }
        if closing {
            let mut retained = retained.into_iter();
            programs.retain(|_| retained.next().expect("prepared membership"));
        }
        if let Some(anchor) = anchor {
            programs.push(anchor);
        }
        *current = next_current;
        buffer.commit();
        Ok(())
    }
}
