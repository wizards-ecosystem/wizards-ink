use super::*;

type Continuation = Box<dyn FnOnce(&mut Checker<'_>, &mut Traversal)>;

pub(super) struct Traversal {
    pending: Vec<Continuation>,
    pub(super) module: ModuleId,
    pub(super) owner: Owner,
    pub(super) env: Env,
    pub(super) state: WalkState,
    pub(super) value: ChannelValue,
    pub(super) actuals: Vec<ChannelValue>,
}

pub(super) struct Caller {
    module: ModuleId,
    owner: Owner,
    env: Env,
}

impl Traversal {
    pub(super) fn defer(&mut self, resume: impl FnOnce(&mut Checker<'_>, &mut Self) + 'static) {
        self.pending.push(Box::new(resume));
    }

    pub(super) fn expr(&mut self, expr: ExprId) {
        self.defer(move |checker, work| checker.enter_expr(expr, work));
    }

    pub(super) fn finish_expr(&mut self, expr: ExprId) {
        self.defer(move |checker, work| {
            let value = std::mem::take(&mut work.value);
            work.defer(move |checker, work| {
                if let Some(slot) = checker.tables(work.module).linear_temps.get(&expr) {
                    work.env.locals.insert(*slot, value.clone());
                    work.env.born.insert(*slot, work.state.suspensions);
                }
                work.value = value;
            });
            checker.enter_cleanup(checker.ast(work.module).expr(expr).span, work);
        });
    }

    pub(super) fn unit(&mut self) {
        self.defer(|_, work| work.value = ChannelValue::default());
    }

    pub(super) fn enter(&mut self, module: ModuleId, owner: Owner, env: Env) -> Caller {
        Caller {
            module: std::mem::replace(&mut self.module, module),
            owner: std::mem::replace(&mut self.owner, owner),
            env: std::mem::replace(&mut self.env, env),
        }
    }

    pub(super) fn restore(&mut self, caller: Caller) {
        self.module = caller.module;
        self.owner = caller.owner;
        self.env = caller.env;
    }
}

impl Checker<'_> {
    pub(super) fn walk_expr(
        &mut self,
        module: ModuleId,
        expr: ExprId,
        env: &mut Env,
        owner: Owner,
        state: &mut WalkState,
    ) -> ChannelValue {
        let mut work = Traversal {
            pending: Vec::new(),
            module,
            owner,
            env: std::mem::take(env),
            state: std::mem::replace(state, WalkState::scan(Vec::new())),
            value: ChannelValue::default(),
            actuals: Vec::new(),
        };
        work.expr(expr);
        while let Some(resume) = work.pending.pop() {
            resume(self, &mut work);
        }
        *env = work.env;
        *state = work.state;
        work.value
    }
}
