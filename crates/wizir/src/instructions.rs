macro_rules! instructions {
    ($callback:ident) => {
        $callback! {
            0 Int(dst: Reg, value: i64),
            1 Float(dst: Reg, value: f64),
            #[doc = "`dst`, index into the number pool."]
            2 Number(dst: Reg, index: u32),
            3 Bool(dst: Reg, value: bool),
            #[doc = "`dst`, index into the string pool."]
            4 Str(dst: Reg, index: u32),
            5 Unit(dst: Reg),
            #[doc = "Copies or transfers a slot without reading through a cell."]
            6 Assign(dst: Reg, source: Operand),
            #[doc = "Ends one register's ownership at its CFG-proven last use."]
            7 Release(reg: Reg),
            8 FnRef(dst: Reg, id: FnId),
            9 BuiltinRef(dst: Reg, id: BuiltinId),
            10 StructCtorRef(dst: Reg, id: StructId),
            11 VariantRef(dst: Reg, id: EnumId, variant: u32),
            12 ConstRef(dst: Reg, id: ConstId),
            #[doc = "Reads a binding, following a cell or a capture."]
            13 Load(dst: Reg, source: Operand),
            #[doc = "Writes a binding, through a cell when the slot has one."]
            14 Store(target: Place, source: Operand),
            15 AddInt(dst: Reg, left: Reg, right: Reg),
            16 SubInt(dst: Reg, left: Reg, right: Reg),
            17 MulInt(dst: Reg, left: Reg, right: Reg),
            18 DivInt(dst: Reg, left: Reg, right: Reg),
            19 RemInt(dst: Reg, left: Reg, right: Reg),
            20 AddIntImm(dst: Reg, source: Reg, value: i64),
            21 SubIntImm(dst: Reg, source: Reg, value: i64),
            22 MulIntImm(dst: Reg, source: Reg, value: i64),
            23 DivIntImm(dst: Reg, source: Reg, value: i64),
            24 RemIntImm(dst: Reg, source: Reg, value: i64),
            25 NegInt(dst: Reg, source: Reg),
            26 AddFloat(dst: Reg, left: Reg, right: Reg),
            27 SubFloat(dst: Reg, left: Reg, right: Reg),
            28 MulFloat(dst: Reg, left: Reg, right: Reg),
            29 DivFloat(dst: Reg, left: Reg, right: Reg),
            30 RemFloat(dst: Reg, left: Reg, right: Reg),
            31 NegFloat(dst: Reg, source: Reg),
            32 Numeric(dst: Reg, left: Reg, right: Reg, numeric: Numeric),
            33 NumericUnary(dst: Reg, source: Reg, numeric: Numeric),
            34 Not(dst: Reg, source: Reg),
            35 Eq(dst: Reg, left: Reg, right: Reg),
            36 Ne(dst: Reg, left: Reg, right: Reg),
            37 Lt(dst: Reg, left: Reg, right: Reg),
            38 Le(dst: Reg, left: Reg, right: Reg),
            39 Gt(dst: Reg, left: Reg, right: Reg),
            40 Ge(dst: Reg, left: Reg, right: Reg),
            41 Jump(target: u32),
            42 JumpIfFalse(reg: Reg, target: u32),
            43 JumpIfTrue(reg: Reg, target: u32),
            #[doc = "Branches when an exclusive integer range has reached its limit."]
            44 JumpIfIntGe(left: Reg, right: Reg, target: u32),
            #[doc = "Increments an integer range index with overflow checking and takes its loop's back-edge."]
            45 IncrementInt(reg: Reg, target: u32),
            46 Return(reg: Reg),
            #[doc = "Scratch register, plan: structurally closes one reverse-lexical scope plan."]
            47 Cleanup(scratch: Reg, plan: u32),
            #[doc = "`dst`, first register of the run, how many."]
            48 List(dst: Reg, start: Reg, count: u32),
            49 Tuple(dst: Reg, start: Reg, count: u32),
            50 Set(dst: Reg),
            51 Deque(dst: Reg),
            #[doc = "Keys and values interleaved; the count is the number of pairs."]
            52 MapLit(dst: Reg, start: Reg, pairs: u32, cleanup_displaced: bool),
            #[doc = "`dst`, body, index into the capture table."]
            53 Closure(dst: Reg, body: BodyId, captures: u32),
            #[doc = "`dst`, source operand; a missing map key reads as `None`."]
            54 ReadPath(dst: Reg, source: Operand),
            #[doc = "Target place, value: rewrites the binding through the path."]
            55 WritePath(target: Place, source: Operand),
            #[doc = "Root, target path, tuple, source path: moves one tuple-assignment leaf, leaving a hole."]
            56 TupleWrite(root: Root, path: u32, tuple: Reg, source_path: u32, class: OwnershipClass),
            #[doc = "Root, path: walks a place for its trap alone; it is taken once the call is ready to run, so nothing can run in between and read the hole."]
            57 CheckPlace(root: Root, path: u32),
            58 Decompose(dst: Reg, source: Operand, declaration: u32),
            #[doc = "`dst`, callee, first argument register, count, writeback table index (`0` is empty)."]
            59 Call(dst: Reg, callee: Callee, start: Reg, count: u32, writebacks: u32),
            #[doc = "A default argument, compiled as its own body in the callee's module."]
            60 CallDefault(dst: Reg, body: BodyId),
            #[doc = "`dst`, first part register, count: parts render in display form."]
            61 Concat(dst: Reg, start: Reg, count: u32),
            #[doc = "`dst`, source, index into the format-spec table."]
            62 Format(dst: Reg, source: Reg, spec: u32),
            #[doc = "`dst` is true when `src` is that variant."]
            63 IsVariant(dst: Reg, source: Reg, id: EnumId, variant: u32),
            64 Some(dst: Reg, source: Operand),
            65 None(dst: Reg),
            #[doc = "The number of elements a `for` will visit."]
            66 IterLen(dst: Reg, source: Reg),
            #[doc = "Steps the cursor past a map removal's tombstones ([ADR-0095]); emitted only for a map."]
            67 IterAdvance(dst: Reg, source: Reg),
            #[doc = "The element at an index: a list item, or a `(key, value)` pair."]
            68 IterElem(dst: Reg, source: Operand, index: Reg),
            69 Panic(reg: Reg),
            #[doc = "Ends a path the source rules exclude, after divergence or exhaustive selection."]
            70 Unreachable,
            #[doc = "Starts the thunk in `src` on a green task attached to the innermost open scope."]
            71 Spawn(dst: Reg, source: Reg),
            #[doc = "Runs the thunk in `closure` as the one child of a fault domain and answers its `Result<T, Fault>`; a `Restart` in `policy` runs a faulted body again. Re-runs when it parks, so it has no resume point."]
            72 Supervise(dst: Reg, closure: Reg, policy: Option<Reg>),
            73 ScopeEnter,
            #[doc = "Waits for every task of the innermost scope; re-runs when it parks, so it has no resume point."]
            74 ScopeExit,
            #[doc = "A loop's one fuel checkpoint per iteration ([R-SCHEDULE])."]
            75 BackEdge(target: u32),
            #[doc = "`dst`, conformance, first register of its bounds' dictionaries, how many."]
            76 Dictionary(dst: Reg, conformance: u32, start: Reg, count: u32),
        }
    };
}

impl Op {
    #[doc = "The one definition of what the instruction does to registers, which every pass reads; its plan's are [`Effects::of_plan`]."]
    #[expect(clippy::match_same_arms, reason = "one arm per instruction row")]
    pub fn effects(self, tables: Tables<'_>) -> Effects {
        let mut effects = Effects::default();
        match self {
            Self::Int(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::Float(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::Number(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::Bool(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::Str(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::Unit(dst) => {
                effects.add(dst, Access::Write);
            }
            Self::Assign(dst, source) => {
                effects.operand(tables, source);
                effects.add(dst, Access::Write);
            }
            Self::Release(reg) => {
                effects.add(reg, Access::Drop);
            }
            Self::FnRef(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::BuiltinRef(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::StructCtorRef(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::VariantRef(dst, _, _) => {
                effects.add(dst, Access::Write);
            }
            Self::ConstRef(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::Load(dst, source) => {
                effects.operand(tables, source);
                effects.add(dst, Access::Write);
            }
            Self::Store(target, source) => {
                effects.operand(tables, source);
                effects.root(target.root, Access::Write);
            }
            Self::AddInt(dst, left, right) => {
                effects.add(left, Access::Read(Need::Int));
                effects.add(right, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::SubInt(dst, left, right) => {
                effects.add(left, Access::Read(Need::Int));
                effects.add(right, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::MulInt(dst, left, right) => {
                effects.add(left, Access::Read(Need::Int));
                effects.add(right, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::DivInt(dst, left, right) => {
                effects.add(left, Access::Read(Need::Int));
                effects.add(right, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::RemInt(dst, left, right) => {
                effects.add(left, Access::Read(Need::Int));
                effects.add(right, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::AddIntImm(dst, source, _) => {
                effects.add(source, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::SubIntImm(dst, source, _) => {
                effects.add(source, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::MulIntImm(dst, source, _) => {
                effects.add(source, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::DivIntImm(dst, source, _) => {
                effects.add(source, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::RemIntImm(dst, source, _) => {
                effects.add(source, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::NegInt(dst, source) => {
                effects.add(source, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::AddFloat(dst, left, right) => {
                effects.add(left, Access::Read(Need::Float));
                effects.add(right, Access::Read(Need::Float));
                effects.add(dst, Access::Write);
            }
            Self::SubFloat(dst, left, right) => {
                effects.add(left, Access::Read(Need::Float));
                effects.add(right, Access::Read(Need::Float));
                effects.add(dst, Access::Write);
            }
            Self::MulFloat(dst, left, right) => {
                effects.add(left, Access::Read(Need::Float));
                effects.add(right, Access::Read(Need::Float));
                effects.add(dst, Access::Write);
            }
            Self::DivFloat(dst, left, right) => {
                effects.add(left, Access::Read(Need::Float));
                effects.add(right, Access::Read(Need::Float));
                effects.add(dst, Access::Write);
            }
            Self::RemFloat(dst, left, right) => {
                effects.add(left, Access::Read(Need::Float));
                effects.add(right, Access::Read(Need::Float));
                effects.add(dst, Access::Write);
            }
            Self::NegFloat(dst, source) => {
                effects.add(source, Access::Read(Need::Float));
                effects.add(dst, Access::Write);
            }
            Self::Numeric(dst, left, right, numeric) => {
                effects.number(tables, left, numeric);
                effects.number_or_shift(tables, right, numeric);
                effects.add(dst, Access::Write);
            }
            Self::NumericUnary(dst, source, numeric) => {
                effects.number(tables, source, numeric);
                effects.add(dst, Access::Write);
            }
            Self::Not(dst, source) => {
                effects.add(source, Access::Read(Need::Bool));
                effects.add(dst, Access::Write);
            }
            Self::Eq(dst, left, right) => {
                effects.add(left, Access::Read(Need::Any));
                effects.add(right, Access::Read(Need::Any));
                effects.add(dst, Access::Write);
            }
            Self::Ne(dst, left, right) => {
                effects.add(left, Access::Read(Need::Any));
                effects.add(right, Access::Read(Need::Any));
                effects.add(dst, Access::Write);
            }
            Self::Lt(dst, left, right) => {
                effects.add(left, Access::Read(Need::Any));
                effects.add(right, Access::Read(Need::Any));
                effects.add(dst, Access::Write);
            }
            Self::Le(dst, left, right) => {
                effects.add(left, Access::Read(Need::Any));
                effects.add(right, Access::Read(Need::Any));
                effects.add(dst, Access::Write);
            }
            Self::Gt(dst, left, right) => {
                effects.add(left, Access::Read(Need::Any));
                effects.add(right, Access::Read(Need::Any));
                effects.add(dst, Access::Write);
            }
            Self::Ge(dst, left, right) => {
                effects.add(left, Access::Read(Need::Any));
                effects.add(right, Access::Read(Need::Any));
                effects.add(dst, Access::Write);
            }
            Self::Jump(_) => {
            }
            Self::JumpIfFalse(reg, _) => {
                effects.add(reg, Access::Read(Need::Bool));
            }
            Self::JumpIfTrue(reg, _) => {
                effects.add(reg, Access::Read(Need::Bool));
            }
            Self::JumpIfIntGe(left, right, _) => {
                effects.add(left, Access::Read(Need::Int));
                effects.add(right, Access::Read(Need::Int));
            }
            Self::IncrementInt(reg, _) => {
                effects.add(reg, Access::Update(Need::Int));
            }
            Self::Return(reg) => {
                effects.add(reg, Access::Read(Need::Any));
            }
            Self::Cleanup(scratch, plan) => {
                effects.cleanup(tables, plan);
                effects.add(scratch, Access::Clobber);
            }
            Self::List(dst, start, count) => {
                effects.take_run(tables, start, count);
                effects.add(dst, Access::Write);
            }
            Self::Tuple(dst, start, count) => {
                effects.take_run(tables, start, count);
                effects.add(dst, Access::Write);
            }
            Self::Set(dst) => {
                effects.add(dst, Access::Write);
            }
            Self::Deque(dst) => {
                effects.add(dst, Access::Write);
            }
            Self::MapLit(dst, start, pairs, _) => {
                effects.take_pairs(tables, start, pairs);
                effects.add(dst, Access::Write);
            }
            Self::Closure(dst, _, captures) => {
                effects.captures(tables, captures);
                effects.add(dst, Access::Write);
            }
            Self::ReadPath(dst, source) => {
                effects.operand(tables, source);
                effects.add(dst, Access::Write);
            }
            Self::WritePath(target, source) => {
                effects.update_place(tables, target);
                effects.operand(tables, source);
            }
            Self::TupleWrite(root, path, tuple, source_path, _) => {
                effects.assign_place(tables, root, path);
                effects.add(tuple, Access::Update(Need::Any));
                effects.selectors(tables, source_path);
            }
            Self::CheckPlace(root, path) => {
                effects.check_place(tables, root, path);
            }
            Self::Decompose(dst, source, _) => {
                effects.operand(tables, source);
                effects.add(dst, Access::Write);
            }
            Self::Call(dst, callee, start, count, writebacks) => {
                effects.call(tables, callee, start, count, writebacks);
                effects.add(dst, Access::Write);
            }
            Self::CallDefault(dst, _) => {
                effects.add(dst, Access::Write);
            }
            Self::Concat(dst, start, count) => {
                effects.read_run(tables, start, count);
                effects.add(dst, Access::Write);
            }
            Self::Format(dst, source, _) => {
                effects.add(source, Access::Read(Need::Any));
                effects.add(dst, Access::Write);
            }
            Self::IsVariant(dst, source, _, _) => {
                effects.add(source, Access::Inspect);
                effects.add(dst, Access::Write);
            }
            Self::Some(dst, source) => {
                effects.operand(tables, source);
                effects.add(dst, Access::Write);
            }
            Self::None(dst) => {
                effects.add(dst, Access::Write);
            }
            Self::IterLen(dst, source) => {
                effects.add(source, Access::Inspect);
                effects.add(dst, Access::Write);
            }
            Self::IterAdvance(dst, source) => {
                effects.add(source, Access::Inspect);
                effects.add(dst, Access::Update(Need::Int));
            }
            Self::IterElem(dst, source, index) => {
                effects.element(tables, source);
                effects.add(index, Access::Read(Need::Int));
                effects.add(dst, Access::Write);
            }
            Self::Panic(reg) => {
                effects.add(reg, Access::Read(Need::Any));
            }
            Self::Unreachable => {
            }
            Self::Spawn(dst, source) => {
                effects.add(source, Access::Take(Need::Boxed));
                effects.add(dst, Access::Write);
            }
            Self::Supervise(dst, closure, policy) => {
                effects.add(closure, Access::Take(Need::Boxed));
                if let Some(reg) = policy {
                    effects.add(reg, Access::Take(Need::Boxed));
                }
                effects.add(dst, Access::Write);
            }
            Self::ScopeEnter => {
            }
            Self::ScopeExit => {
            }
            Self::BackEdge(_) => {
            }
            Self::Dictionary(dst, _, start, count) => {
                effects.take_run(tables, start, count);
                effects.add(dst, Access::Write);
            }
        }
        effects
    }

    #[doc = "Where the instruction's result type comes from, as its row's `result` states it."]
    #[expect(clippy::match_same_arms, reason = "one arm per instruction row")]
    pub fn result_rule(self) -> ResultRule {
        match self {
            Self::Int(_, _) => ResultRule::Fixed(Base::Int),
            Self::Float(_, _) => ResultRule::Fixed(Base::Float),
            Self::Number(_, index) => ResultRule::Number(index),
            Self::Bool(_, _) => ResultRule::Fixed(Base::Bool),
            Self::Str(_, _) => ResultRule::Fixed(Base::Str),
            Self::Unit(_) => ResultRule::Fixed(Base::Unit),
            Self::Assign(_, source) => ResultRule::Operand(source),
            Self::Release(_) => ResultRule::Nothing,
            Self::FnRef(_, id) => ResultRule::Function(id),
            Self::BuiltinRef(_, id) => ResultRule::Builtin(id),
            Self::StructCtorRef(_, id) => ResultRule::Constructor(id),
            Self::VariantRef(_, id, variant) => ResultRule::Variant(id, variant),
            Self::ConstRef(_, id) => ResultRule::Constant(id),
            Self::Load(_, source) => ResultRule::Operand(source),
            Self::Store(target, source) => ResultRule::Store(target, source),
            Self::AddInt(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::SubInt(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::MulInt(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::DivInt(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::RemInt(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::AddIntImm(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::SubIntImm(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::MulIntImm(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::DivIntImm(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::RemIntImm(_, _, _) => ResultRule::Fixed(Base::Int),
            Self::NegInt(_, _) => ResultRule::Fixed(Base::Int),
            Self::AddFloat(_, _, _) => ResultRule::Fixed(Base::Float),
            Self::SubFloat(_, _, _) => ResultRule::Fixed(Base::Float),
            Self::MulFloat(_, _, _) => ResultRule::Fixed(Base::Float),
            Self::DivFloat(_, _, _) => ResultRule::Fixed(Base::Float),
            Self::RemFloat(_, _, _) => ResultRule::Fixed(Base::Float),
            Self::NegFloat(_, _) => ResultRule::Fixed(Base::Float),
            Self::Numeric(_, _, _, numeric) => ResultRule::Fixed(Base::Number(numeric.kind)),
            Self::NumericUnary(_, _, numeric) => ResultRule::Fixed(Base::Number(numeric.kind)),
            Self::Not(_, _) => ResultRule::Fixed(Base::Bool),
            Self::Eq(_, _, _) => ResultRule::Fixed(Base::Bool),
            Self::Ne(_, _, _) => ResultRule::Fixed(Base::Bool),
            Self::Lt(_, _, _) => ResultRule::Fixed(Base::Bool),
            Self::Le(_, _, _) => ResultRule::Fixed(Base::Bool),
            Self::Gt(_, _, _) => ResultRule::Fixed(Base::Bool),
            Self::Ge(_, _, _) => ResultRule::Fixed(Base::Bool),
            Self::Jump(_) => ResultRule::Nothing,
            Self::JumpIfFalse(_, _) => ResultRule::Nothing,
            Self::JumpIfTrue(_, _) => ResultRule::Nothing,
            Self::JumpIfIntGe(_, _, _) => ResultRule::Nothing,
            Self::IncrementInt(_, _) => ResultRule::Fixed(Base::Int),
            Self::Return(_) => ResultRule::Nothing,
            Self::Cleanup(_, _) => ResultRule::Nothing,
            Self::List(_, start, count) => ResultRule::List(start, count),
            Self::Tuple(_, start, count) => ResultRule::Tuple(start, count),
            Self::Set(_) => ResultRule::Fixed(Base::Set),
            Self::Deque(_) => ResultRule::Fixed(Base::Deque),
            Self::MapLit(_, start, pairs, _) => ResultRule::Map(start, pairs),
            Self::Closure(_, body, _) => ResultRule::Closure(body),
            Self::ReadPath(_, source) => ResultRule::Path(source),
            Self::WritePath(_, _) => ResultRule::Nothing,
            Self::TupleWrite(_, _, tuple, source_path, _) => ResultRule::Element(tuple, source_path),
            Self::CheckPlace(_, _) => ResultRule::Nothing,
            Self::Decompose(_, source, declaration) => ResultRule::Fields(source, declaration),
            Self::Call(_, callee, _, _, _) => ResultRule::Call(callee),
            Self::CallDefault(_, body) => ResultRule::Body(body),
            Self::Concat(_, _, _) => ResultRule::Fixed(Base::Str),
            Self::Format(_, _, _) => ResultRule::Fixed(Base::Str),
            Self::IsVariant(_, _, _, _) => ResultRule::Fixed(Base::Bool),
            Self::Some(_, source) => ResultRule::Some(source),
            Self::None(_) => ResultRule::Fixed(Base::Option),
            Self::IterLen(_, _) => ResultRule::Fixed(Base::Int),
            Self::IterAdvance(_, _) => ResultRule::Fixed(Base::Int),
            Self::IterElem(_, source, _) => ResultRule::Item(source),
            Self::Panic(_) => ResultRule::Nothing,
            Self::Unreachable => ResultRule::Nothing,
            Self::Spawn(_, source) => ResultRule::Task(source),
            Self::Supervise(_, closure, _) => ResultRule::Supervised(closure),
            Self::ScopeEnter => ResultRule::Nothing,
            Self::ScopeExit => ResultRule::Nothing,
            Self::BackEdge(_) => ResultRule::Nothing,
            Self::Dictionary(_, conformance, start, count) => ResultRule::Dictionary(conformance, start, count),
        }
    }
}
