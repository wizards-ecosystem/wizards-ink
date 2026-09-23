use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::PRELUDE;

use super::{Db, SourceFile, operation};

const PRELUDE_SOURCE: &str = include_str!("../prelude.wzi");

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[doc(hidden)]
pub struct ModuleOrigin {
    prelude: bool,
}

#[salsa::input(constructor = new_salsa)]
pub(crate) struct ModuleFile {
    #[returns(copy)]
    pub source: SourceFile,
    #[returns(ref)]
    pub name: String,
    #[returns(copy)]
    origin: ModuleOrigin,
}

impl ModuleFile {
    pub(crate) fn new(
        request: &CompilerRequest,
        db: &dyn Db,
        source: SourceFile,
        name: String,
    ) -> Result<Self, CompilerError> {
        Self::new_with_origin(request, db, source, name, ModuleOrigin::default())
    }

    pub(super) fn new_prelude(
        request: &CompilerRequest,
        db: &dyn Db,
        source: SourceFile,
        name: String,
    ) -> Result<Self, CompilerError> {
        Self::new_with_origin(request, db, source, name, ModuleOrigin { prelude: true })
    }

    fn new_with_origin(
        request: &CompilerRequest,
        db: &dyn Db,
        source: SourceFile,
        name: String,
        origin: ModuleOrigin,
    ) -> Result<Self, CompilerError> {
        request.poll()?;
        Ok(Self::new_salsa(db, source, name, origin))
    }
}

/// Reads every field of `file`, which makes it a dependency of the calling query.
pub(super) fn depend_on_source(db: &dyn Db, file: SourceFile) {
    file.path(db);
    file.text(db);
}

/// Reads every field of `module` and of its source, which makes them
/// dependencies of the calling query.
pub(super) fn depend_on_module(db: &dyn Db, module: ModuleFile) {
    module.name(db);
    module.origin(db);
    depend_on_source(db, module.source(db));
}

pub(super) struct ModuleView<'db> {
    pub(super) name: &'db str,
    pub(super) path: &'db str,
    pub(super) text: &'db str,
    pub(super) is_prelude: bool,
}

pub(super) fn module_view<'db>(
    request: &CompilerRequest,
    db: &'db dyn Db,
    module: ModuleFile,
) -> Result<ModuleView<'db>, CompilerError> {
    let source = module.source(db);
    let name = module.name(db);
    let origin = module.origin(db);
    let path = source.path(db);
    let text = source.text(db);
    request.poll()?;
    if origin.prelude && (name != PRELUDE || path != PRELUDE || text != PRELUDE_SOURCE) {
        return Err(request.control().stop_error(CompilerError::Invalidated));
    }
    request.poll()?;
    Ok(ModuleView {
        name,
        path,
        text,
        is_prelude: origin.prelude,
    })
}

#[doc(hidden)]
pub struct ImplicitPrelude {
    shared: Arc<PreludeShared>,
}

struct PreludeShared {
    state: Mutex<PreludeState>,
    changed: Condvar,
    #[cfg(test)]
    waiters: std::sync::atomic::AtomicUsize,
}

impl PreludeShared {
    fn stop_waiter(&self, stopped: &AtomicBool) {
        stopped.store(true, Ordering::Release);
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(state);
        self.changed.notify_all();
    }
}

enum PreludeState {
    Empty,
    Building,
    Ready(ModuleFile),
}

struct PreludeBuild {
    shared: Arc<PreludeShared>,
    active: bool,
}

impl Default for ImplicitPrelude {
    fn default() -> Self {
        Self {
            shared: Arc::new(PreludeShared {
                state: Mutex::new(PreludeState::Empty),
                changed: Condvar::new(),
                #[cfg(test)]
                waiters: std::sync::atomic::AtomicUsize::new(0),
            }),
        }
    }
}

impl ImplicitPrelude {
    pub(crate) fn get(
        &self,
        request: &CompilerRequest,
        db: &dyn Db,
    ) -> Result<ModuleFile, CompilerError> {
        operation::require_detached(request)?;
        let source = PRELUDE_SOURCE;
        request.admit_module(PRELUDE, source, PRELUDE, true)?;
        self.get_or_build(
            request,
            |input| {
                module_view(request, db, input)?;
                Ok(input)
            },
            || {
                let path = request.copy_text(PRELUDE)?;
                let name = request.copy_text(PRELUDE)?;
                let text = request.copy_text(source)?;
                request.poll()?;
                let file = SourceFile::new(request, db, path, text)?;
                let module = ModuleFile::new_prelude(request, db, file, name)?;
                request.poll()?;
                Ok(module)
            },
        )
    }

    fn get_or_build(
        &self,
        request: &CompilerRequest,
        mut validate: impl FnMut(ModuleFile) -> Result<ModuleFile, CompilerError>,
        build: impl FnOnce() -> Result<ModuleFile, CompilerError>,
    ) -> Result<ModuleFile, CompilerError> {
        let mut build = Some(build);
        loop {
            request.poll()?;
            let action = {
                let mut state = self
                    .shared
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                match *state {
                    PreludeState::Empty => {
                        *state = PreludeState::Building;
                        PreludeAction::Build
                    }
                    PreludeState::Building => PreludeAction::Wait,
                    PreludeState::Ready(input) => PreludeAction::Ready(input),
                }
            };
            match action {
                PreludeAction::Ready(input) => return validate(input),
                PreludeAction::Wait => self.wait_for_change(request)?,
                PreludeAction::Build => {
                    let mut lease = PreludeBuild {
                        shared: Arc::clone(&self.shared),
                        active: true,
                    };
                    return self.with_stop_wake(request, |stopped| {
                        let input = build
                            .take()
                            .expect("an implicit prelude caller builds at most once")(
                        )?;
                        request.poll()?;
                        match lease.publish(input, stopped) {
                            PreludePublication::Published => Ok(input),
                            PreludePublication::Stopped => Err(request
                                .control()
                                .stop_reason()
                                .unwrap_or(CompilerError::Invalidated)),
                            PreludePublication::Invalidated => {
                                Err(request.control().stop_error(CompilerError::Invalidated))
                            }
                        }
                    });
                }
            }
        }
    }

    fn wait_for_change(&self, request: &CompilerRequest) -> Result<(), CompilerError> {
        self.with_stop_wake(request, |stopped| {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            #[cfg(test)]
            let waiting = WaiterCount::new(&self.shared.waiters);
            while matches!(*state, PreludeState::Building) && !stopped.load(Ordering::Acquire) {
                state = self
                    .shared
                    .changed
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            #[cfg(test)]
            drop(waiting);
            let was_stopped = stopped.load(Ordering::Acquire);
            drop(state);
            if was_stopped {
                return Err(request
                    .control()
                    .stop_reason()
                    .unwrap_or(CompilerError::Invalidated));
            }
            request.poll()
        })
    }

    fn with_stop_wake<T>(
        &self,
        request: &CompilerRequest,
        work: impl FnOnce(&AtomicBool) -> Result<T, CompilerError>,
    ) -> Result<T, CompilerError> {
        let stopped = Arc::new(AtomicBool::new(false));
        let callback_stopped = Arc::clone(&stopped);
        let callback_shared = Arc::clone(&self.shared);
        let registration = request.control().register_signal(move || {
            callback_shared.stop_waiter(&callback_stopped);
        })?;
        request.poll()?;
        let result = work(&stopped);
        drop(registration);
        match result {
            Ok(value) => {
                request.poll()?;
                Ok(value)
            }
            Err(error) => Err(error),
        }
    }

    #[cfg(test)]
    fn waiter_count(&self) -> usize {
        self.shared.waiters.load(Ordering::SeqCst)
    }
}

enum PreludeAction {
    Ready(ModuleFile),
    Build,
    Wait,
}

#[derive(Clone, Copy)]
enum PreludePublication {
    Published,
    Stopped,
    Invalidated,
}

impl PreludeBuild {
    fn publish(&mut self, input: ModuleFile, stopped: &AtomicBool) -> PreludePublication {
        let publication = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if stopped.load(Ordering::Acquire) {
                PreludePublication::Stopped
            } else if matches!(*state, PreludeState::Building) {
                *state = PreludeState::Ready(input);
                PreludePublication::Published
            } else {
                PreludePublication::Invalidated
            }
        };
        if matches!(publication, PreludePublication::Published) {
            self.active = false;
            self.shared.changed.notify_all();
        }
        publication
    }
}

impl Drop for PreludeBuild {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let reset = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if matches!(*state, PreludeState::Building) {
                *state = PreludeState::Empty;
                true
            } else {
                false
            }
        };
        if reset {
            self.shared.changed.notify_all();
        }
    }
}

#[cfg(test)]
struct WaiterCount<'a>(&'a std::sync::atomic::AtomicUsize);

#[cfg(test)]
impl<'a> WaiterCount<'a> {
    fn new(waiters: &'a std::sync::atomic::AtomicUsize) -> Self {
        waiters.fetch_add(1, Ordering::SeqCst);
        Self(waiters)
    }
}

#[cfg(test)]
impl Drop for WaiterCount<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests;
