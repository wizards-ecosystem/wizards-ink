use super::{
    Boundary, Cause, Failure, Handle, Place, Progress, Reply, Request, Runnable, Scheduler, Scope,
    ScopeAction, TaskKey,
};

impl Runnable {
    /// A failure of its own is leaving a scope, or its last frame waits for detached children.
    pub(super) fn unwinding(&self) -> bool {
        self.raised.is_some()
            || matches!(
                self.request,
                Request::Finish | Request::Scope(ScopeAction::Unwind, _)
            )
    }
}

impl Scope {
    fn take_handles(&mut self) -> Vec<Handle> {
        self.handles.drain(..).map(|entry| entry.handle).collect()
    }

    /// The handles of the children that retired; those still live move to the front of the ledger.
    fn take_finished(&mut self) -> Vec<Handle> {
        let mut finished = Vec::new();
        let mut live = Vec::new();
        for (index, entry) in self.handles.drain(..).enumerate() {
            if let Some(&key) = self.children.get(&index) {
                live.push((key, entry));
            } else {
                finished.push(entry.handle);
            }
        }
        self.children.clear();
        for (index, (key, entry)) in live.into_iter().enumerate() {
            self.children.insert(index, key);
            self.handles.push(entry);
        }
        finished
    }

    fn ledger(&self) -> Vec<(usize, TaskKey)> {
        self.children.iter().map(|(&at, &key)| (at, key)).collect()
    }

    /// Takes over `scope`'s children and results, answering where each child now is.
    fn adopt(&mut self, scope: Self) -> Vec<(usize, TaskKey)> {
        let offset = self.handles.len();
        let moved: Vec<_> = scope
            .children
            .into_iter()
            .map(|(at, key)| (at + offset, key))
            .collect();
        self.children.extend(moved.iter().copied());
        self.handles.extend(scope.handles);
        moved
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
            .filter(|task| task.key != TaskKey::ROOT && task.unwinding())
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

    fn attach(&mut self, children: &[(usize, TaskKey)], owner: TaskKey, place: Place) {
        for &(child, key) in children {
            let parent = self
                .tasks
                .get_task_mut(key)
                .expect("a live child")
                .parent
                .as_mut()
                .expect("the child has an owner");
            parent.owner = owner;
            parent.place = place;
            parent.child = child;
        }
    }

    pub(super) fn leave_scope(&mut self, task: &mut Runnable, stalled: bool) -> Progress {
        let scope = task.scopes.last().expect("leaving a scope");
        if !scope.children.is_empty() && !stalled {
            return Progress::Park;
        }
        let mut scope = task.scopes.pop().expect("a scope to leave");
        let raised = task.raised.take();
        if scope.children.is_empty() {
            return Progress::Resume(if scope.boundary == Boundary::Domain && raised.is_none() {
                let failure = scope.failure.take();
                Reply::Domain(scope.take_handles(), failure)
            } else {
                let failure = scope.undelivered();
                Reply::Retired(scope.take_handles(), suppressing(raised, failure))
            });
        }
        let mut deadlock = Failure::new(Cause::Deadlock);
        match task.request {
            Request::Scope(_, site) => deadlock.trace.push(site),
            Request::Supervise(spawn) => deadlock.trace.push(spawn.site),
            _ => unreachable!("only a scope exit waits for its children"),
        }
        let finished = scope.take_finished();
        let last = task.detached.last_key_value().map(|(&at, _)| at);
        let at = last.map_or(0, |last| last + 1);
        self.attach(&scope.ledger(), task.key, Place::Detached(at));
        task.detached.insert(at, scope);
        Progress::Resume(Reply::Retired(
            finished,
            suppressing(raised, Some(deadlock)),
        ))
    }

    pub(super) fn finish_scope(&mut self, task: &mut Runnable) -> Progress {
        let stalled = std::mem::take(&mut task.stalled);
        while let Some((&at, scope)) = task.detached.first_key_value() {
            let live = !scope.children.is_empty();
            if live && !stalled && self.can_run(task) {
                return Progress::Park;
            }
            let next = task.detached.keys().nth(1).copied();
            if live && next.is_none() && task.parent.is_none() {
                return self.leave_children(task, at);
            }
            let mut scope = task.detached.remove(&at).expect("a detached scope");
            if !live {
                let failure = scope.undelivered();
                return Progress::Resume(Reply::Retired(scope.take_handles(), failure));
            }
            let failure = scope.undelivered();
            let (owner, place) = match (next, &task.parent) {
                (Some(next), _) => (task.key, Place::Detached(next)),
                (None, Some(parent)) => (parent.owner, parent.place),
                (None, None) => unreachable!("the root leaves its last children"),
            };
            let outer = if owner == task.key {
                &mut *task
            } else {
                self.tasks.get_task_mut(owner).expect("a live scope owner")
            };
            let moved = outer.scope_at(place).adopt(scope);
            self.attach(&moved, owner, place);
            if failure.is_some() {
                return Progress::Resume(Reply::Retired(Vec::new(), failure));
            }
        }
        Progress::Resume(Reply::Ready)
    }

    /// The root's last scope holds children that cannot run: its delivered results close first.
    fn leave_children(&mut self, task: &mut Runnable, at: usize) -> Progress {
        let scope = task.scope_at(Place::Detached(at));
        let finished = scope.take_finished();
        let failure = if finished.is_empty() {
            scope.undelivered()
        } else {
            None
        };
        let live = scope.ledger();
        self.attach(&live, task.key, Place::Detached(at));
        if !finished.is_empty() || failure.is_some() {
            return Progress::Resume(Reply::Retired(finished, failure));
        }

        // No more guest work can run. Unwind the suspended native stacks without
        // entering any further closers, so their Rust locals and counts retire.
        self.discarding = true;
        for op in std::mem::take(&mut self.host_ops).into_keys() {
            self.driver.abandon(op);
        }
        for blocked in self.tasks.iter_mut().flatten() {
            blocked.state.discarding = true;
            blocked.held = None;
            blocked.unlink();
            self.ready.enqueue(blocked.key.slot as usize);
        }
        Progress::Park
    }
}

fn suppressing(primary: Option<Failure>, later: Option<Failure>) -> Option<Failure> {
    match (primary, later) {
        (Some(mut primary), Some(later)) => {
            primary.suppress(later);
            Some(primary)
        }
        (primary, later) => primary.or(later),
    }
}
