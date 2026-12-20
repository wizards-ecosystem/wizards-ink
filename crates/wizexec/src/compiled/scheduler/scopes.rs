use super::{
    Boundary, Cause, Failure, Handle, Progress, Reply, Request, Runnable, Scheduler, Scope,
    ScopeAction, TaskKey,
};

impl Runnable {
    fn waiting_on_children(&self) -> bool {
        match self.request {
            Request::Finish | Request::Scope(ScopeAction::Unwind, _) => true,
            Request::Scope(ScopeAction::Exit, _) => self.scopes.last().is_some_and(|scope| {
                scope.boundary == Boundary::Aborting || scope.failure.is_some() && scope.unwinding
            }),
            Request::Supervise(_) => self.scopes.last().is_some_and(|scope| {
                scope.boundary == Boundary::Aborting || scope.failure.is_some()
            }),
            _ => false,
        }
    }

    /// An unwinding owner parked for its own children, which `[R-DEADLOCK]` wakes before the root.
    fn unwinding_for_children(&self) -> bool {
        match self.request {
            Request::Finish | Request::Scope(ScopeAction::Unwind, _) => true,
            Request::Scope(ScopeAction::Exit, _) | Request::Supervise(_) => {
                self.scopes.last().is_some_and(|scope| scope.unwinding)
            }
            _ => false,
        }
    }

    pub(super) fn deadlock(&self) -> Failure {
        let mut failure = Failure::new(Cause::Deadlock);
        if self.waiting_on_children() {
            match self.request {
                Request::Scope(_, site) => failure.trace.push(site),
                Request::Supervise(spawn) => failure.trace.push(spawn.site),
                _ => {}
            }
        }
        failure
    }
}

impl Scope {
    fn take_finished(&mut self) -> Vec<Handle> {
        let mut finished = Vec::new();
        let mut live = Vec::new();
        for (index, handle) in self.handles.drain(..).enumerate() {
            if let Some(&key) = self.children.get(&index) {
                live.push((key, handle));
            } else {
                finished.push(handle);
            }
        }
        self.children.clear();
        for (index, (key, handle)) in live.into_iter().enumerate() {
            self.children.insert(index, key);
            self.handles.push(handle);
        }
        finished
    }
}

impl Scheduler<'_, '_> {
    /// A task is ready, a host operation is outstanding, or `stall` would wake an unwinding owner other than `current`.
    fn can_run(&self, current: &Runnable) -> bool {
        !self.ready.is_empty()
            || self.host_waits_can_complete()
            || self
                .innermost_owner(Some(current))
                .is_some_and(|slot| slot != current.key.slot as usize)
    }

    /// The unwinding owner parked for its own children, `current` among them, none of whose descendants is one.
    fn innermost_owner(&self, current: Option<&Runnable>) -> Option<usize> {
        let mut owners: Vec<&Runnable> = self
            .tasks
            .iter()
            .flatten()
            .chain(current)
            .filter(|task| task.key != TaskKey::ROOT && task.unwinding_for_children())
            .collect();
        owners.sort_by_key(|task| task.key.slot);
        let mut ancestors = vec![false; self.tasks.len()];
        for task in &owners {
            let mut parent = task.parent.as_ref();
            while let Some(owner) = parent {
                if std::mem::replace(&mut ancestors[owner.owner.slot as usize], true) {
                    break;
                }
                parent = self
                    .tasks
                    .get_task(owner.owner)
                    .or(current.filter(|task| task.key == owner.owner))
                    .expect("a live scope owner")
                    .parent
                    .as_ref();
            }
        }
        owners
            .into_iter()
            .map(|task| task.key.slot as usize)
            .find(|&slot| !ancestors[slot])
    }

    /// Nothing can run: `[R-DEADLOCK]` makes the innermost unwinding owner, or else the root, ready to take it.
    pub(super) fn stall(&mut self) {
        let slot = self.innermost_owner(None).unwrap_or(0);
        let task = self.tasks[slot].as_mut().expect("a live task");
        task.unlink();
        task.stalled = true;
        task.held = None;
        self.ready.enqueue(slot);
    }

    fn attach(
        &mut self,
        children: &[(usize, TaskKey)],
        owner: TaskKey,
        scope: Option<usize>,
        group: Option<usize>,
    ) {
        for &(index, key) in children {
            let parent = self
                .tasks
                .get_task_mut(key)
                .expect("a live child")
                .parent
                .as_mut()
                .expect("the child has an owner");
            parent.owner = owner;
            parent.scope = scope;
            parent.child = index;
            if let Some(group) = group {
                parent.group = group;
            }
        }
    }

    fn detach(&mut self, task: &mut Runnable, mut scope: Scope) -> Vec<Handle> {
        let finished = scope.take_finished();
        let moved = append(&mut task.detached, scope);
        self.attach(&moved, task.key, None, Some(task.groups));
        task.groups += 1;
        finished
    }

    pub(super) fn leave_scope(&mut self, task: &mut Runnable, stalled: bool) -> Progress {
        let scope = task.scopes.last().expect("leaving a scope");
        if !scope.children.is_empty() {
            if matches!(task.request, Request::Scope(ScopeAction::Unwind, _))
                || scope.failure.is_some()
            {
                for &child in scope.children.values() {
                    self.cancel(child);
                }
            }
            if !stalled || !self.ready.is_empty() || self.host_waits_can_complete() {
                return Progress::Park;
            }
            let mut scope = task.scopes.pop().expect("a stalled scope");
            let failure = scope.failure.take();
            let finished = self.detach(task, scope);
            return Progress::Resume(Reply::Retired(finished, failure));
        }
        let scope = task.scopes.pop().expect("a quiescent scope");
        Progress::Resume(if scope.boundary == Boundary::Domain {
            Reply::Domain(scope.handles, scope.failure)
        } else {
            Reply::Retired(scope.handles, scope.failure)
        })
    }

    pub(super) fn finish_scope(&mut self, task: &mut Runnable) -> Progress {
        let stalled = std::mem::take(&mut task.stalled);
        if task.detached.children.is_empty() {
            let scope = std::mem::take(&mut task.detached);
            if scope.handles.is_empty() && scope.failure.is_none() {
                return Progress::Resume(Reply::Ready);
            }
            return Progress::Resume(Reply::Retired(scope.handles, scope.failure));
        }
        if !stalled && self.can_run(task) {
            return Progress::Park;
        }
        if let Some(parent) = &task.parent {
            let failure = task.detached.failure.take();
            let owner = self
                .tasks
                .get_task_mut(parent.owner)
                .expect("a live scope owner");
            let target = match parent.scope {
                Some(index) => &mut owner.scopes[index],
                None => &mut owner.detached,
            };
            let moved = append(target, std::mem::take(&mut task.detached));
            self.attach(&moved, parent.owner, parent.scope, Some(parent.group));
            return Progress::Resume(match failure {
                Some(failure) => Reply::Retired(Vec::new(), Some(failure)),
                None => Reply::Ready,
            });
        }
        let finished = task.detached.take_finished();
        let live: Vec<_> = task
            .detached
            .children
            .iter()
            .map(|(&i, &key)| (i, key))
            .collect();
        self.attach(&live, task.key, None, None);
        if !finished.is_empty() || task.detached.failure.is_some() {
            return Progress::Resume(Reply::Retired(finished, task.detached.failure.take()));
        }

        // No more guest work can run. Unwind the suspended native stacks without
        // entering any further closers, so their Rust locals and counts retire.
        self.discarding = true;
        for op in std::mem::take(&mut self.host_ops).into_keys() {
            self.driver.abandon(op);
        }
        for blocked in self.tasks.iter_mut().flatten() {
            blocked.state.discarding = true;
            blocked.unlink();
            self.ready.enqueue(blocked.key.slot as usize);
        }
        Progress::Park
    }
}

fn append(target: &mut Scope, scope: Scope) -> Vec<(usize, TaskKey)> {
    let offset = target.handles.len();
    let moved: Vec<_> = scope
        .children
        .into_iter()
        .map(|(i, key)| (i + offset, key))
        .collect();
    target.children.extend(moved.iter().copied());
    target.handles.extend(scope.handles);
    if let Some(failure) = scope.failure {
        target.record(failure);
    }
    moved
}
