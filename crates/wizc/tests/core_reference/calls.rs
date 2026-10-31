//! Direct calls between generated functions, with the loops of `loops.rs` in
//! their bodies. One machine step is one transition of the Core relation:
//! `[R-CONTEXT]` order for operands and arguments, `[R-CALL]` for entry,
//! return and `inout` writeback, `[R-CONTROL]` for branches and loops. The
//! machine holds plain integers and names; it shares no type, checker,
//! lowering or runtime value with the compiler.

use super::loops::{self, Begin, Loop, Pass};

/// Functions that call only functions before them, and a `main` that calls
/// them. Every value is an `Int` or a `Bool`.
#[derive(Clone, Debug)]
pub(crate) struct Program {
    pub functions: Vec<Function>,
    pub main: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub(crate) struct Function {
    pub params: Vec<Param>,
    pub body: Vec<Stmt>,
    pub result: Expr,
}

#[derive(Clone, Debug)]
pub(crate) struct Param {
    pub name: String,
    pub inout: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum Expr {
    Int(i64),
    Local(String),
    Add(Box<Self>, Box<Self>),
    Sub(Box<Self>, Box<Self>),
    Less(Box<Self>, Box<Self>),
    Equal(Box<Self>, Box<Self>),
    /// A direct call of the function at this index.
    Call(usize, Vec<Arg>),
}

#[derive(Clone, Debug)]
pub(crate) enum Arg {
    Value(Expr),
    /// `&name`, an `inout` argument.
    Place(String),
}

#[derive(Clone, Debug)]
pub(crate) enum Stmt {
    Let(String, Expr),
    Var(String, Expr),
    Assign(String, Expr),
    /// `name += value`.
    AddAssign(String, Expr),
    /// `print("{label}:{value}")`.
    Print(char, Expr),
    If(Expr, Vec<Self>, Vec<Self>),
    Loop(Loop),
    Break,
    Continue,
    Return(Expr),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Value {
    Int(i64),
    Bool(bool),
}

impl Value {
    fn int(self) -> i64 {
        match self {
            Self::Int(value) => value,
            Self::Bool(_) => panic!("an Int operand"),
        }
    }

    fn bool(self) -> bool {
        match self {
            Self::Bool(value) => value,
            Self::Int(_) => panic!("a Bool operand"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Add,
    Sub,
    Less,
    Equal,
}

/// The transitions a run took, so a population can show it reached each one.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) struct Taken {
    pub calls: usize,
    pub deepest: usize,
    pub writebacks: usize,
    /// Value arguments that read a place the same call passes `inout`.
    pub place_reads: usize,
    pub passes: usize,
    pub empty_loops: usize,
    pub breaks: usize,
    pub continues: usize,
    pub loop_returns: usize,
}

#[derive(PartialEq, Eq, Debug)]
pub(crate) struct Observation {
    pub output: String,
    pub taken: Taken,
}

/// One activation's locals, innermost last; `None` is the hole a taken
/// `inout` place leaves until its writeback.
struct Frame {
    locals: Vec<(String, Option<i64>)>,
}

impl Frame {
    fn read(&self, name: &str) -> i64 {
        self.slot(name)
            .expect("a read of a place nothing has taken")
    }

    fn slot(&self, name: &str) -> Option<i64> {
        self.locals
            .iter()
            .rev()
            .find(|(local, _)| local == name)
            .unwrap_or_else(|| panic!("`{name}` is bound"))
            .1
    }

    fn write(&mut self, name: &str, value: Option<i64>) {
        let slot = self
            .locals
            .iter_mut()
            .rev()
            .find(|(local, _)| local == name)
            .unwrap_or_else(|| panic!("`{name}` is bound"));
        slot.1 = value;
    }
}

enum Work {
    Run(Stmt),
    Eval(Expr),
    Binary(Op),
    Bind(String),
    Store(String),
    Print(char),
    Branch(Vec<Stmt>, Vec<Stmt>),
    /// A block's end: its bindings end.
    Scope(usize),
    /// Every value argument of a call is a value: enter the callee.
    Enter(usize, Vec<Arg>),
    /// An activation's end: deliver its result, writing each `inout`
    /// parameter back to the caller's place, left to right.
    Exit(Vec<(String, String)>),
    /// A `return` with its value, leaving everything up to its `Exit`.
    Return,
    Range(String, Vec<Stmt>),
    Loop(Pass),
}

struct Machine<'program> {
    program: &'program Program,
    work: Vec<Work>,
    values: Vec<Value>,
    frames: Vec<Frame>,
    output: String,
    taken: Taken,
}

impl Machine<'_> {
    fn frame(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("an activation")
    }

    fn pop(&mut self) -> Value {
        self.values.pop().expect("an operand")
    }

    fn block(&mut self, statements: &[Stmt]) {
        let locals = self.frame().locals.len();
        self.work.push(Work::Scope(locals));
        self.statements(statements);
    }

    fn statements(&mut self, statements: &[Stmt]) {
        for statement in statements.iter().rev() {
            self.work.push(Work::Run(statement.clone()));
        }
    }

    /// Leaves the innermost loop's pass: `continue` keeps the loop for its
    /// next pass and `break` ends it. Either ends the pass's bindings.
    fn leave_pass(&mut self, again: bool) {
        loop {
            match self
                .work
                .pop()
                .expect("a loop around `break` or `continue`")
            {
                Work::Loop(pass) => {
                    let locals = pass.locals();
                    self.frame().locals.truncate(locals);
                    if again {
                        self.taken.continues += 1;
                        self.work.push(Work::Loop(pass));
                    } else {
                        self.taken.breaks += 1;
                    }
                    return;
                }
                Work::Exit(_) => panic!("`break` or `continue` outside a loop"),
                _ => {}
            }
        }
    }

    fn step(&mut self) -> bool {
        let Some(item) = self.work.pop() else {
            return false;
        };
        match item {
            Work::Run(statement) => self.run(statement),
            Work::Eval(expr) => self.eval(expr),
            Work::Binary(op) => {
                let right = self.pop();
                let left = self.pop();
                let value = match op {
                    Op::Add => Value::Int(
                        left.int()
                            .checked_add(right.int())
                            .expect("a sum inside the admitted range"),
                    ),
                    Op::Sub => Value::Int(
                        left.int()
                            .checked_sub(right.int())
                            .expect("a difference inside the admitted range"),
                    ),
                    Op::Less => Value::Bool(left.int() < right.int()),
                    Op::Equal => Value::Bool(left == right),
                };
                self.values.push(value);
            }
            Work::Bind(name) => {
                let value = self.pop().int();
                self.frame().locals.push((name, Some(value)));
            }
            Work::Store(name) => {
                let value = self.pop().int();
                self.frame().write(&name, Some(value));
            }
            Work::Print(label) => {
                let value = self.pop().int();
                self.output.push_str(&format!("{label}:{value}\n"));
            }
            Work::Branch(yes, no) => {
                let taken = if self.pop().bool() { yes } else { no };
                self.block(&taken);
            }
            Work::Scope(locals) => self.frame().locals.truncate(locals),
            Work::Enter(callee, arguments) => self.enter(callee, &arguments),
            Work::Exit(writeback) => {
                let result = self.pop();
                let callee = self.frames.pop().expect("the callee's activation");
                for (param, place) in writeback {
                    let value = callee.read(&param);
                    let caller = self.frame();
                    assert_eq!(caller.slot(&place), None, "`{place}` was taken");
                    caller.write(&place, Some(value));
                    self.taken.writebacks += 1;
                }
                self.values.push(result);
            }
            Work::Return => {
                let result = self.pop();
                let mut through_loop = false;
                loop {
                    match self.work.pop().expect("an activation around `return`") {
                        Work::Exit(writeback) => {
                            self.work.push(Work::Exit(writeback));
                            break;
                        }
                        Work::Loop(_) => through_loop = true,
                        _ => {}
                    }
                }
                self.taken.loop_returns += usize::from(through_loop);
                self.values.push(result);
            }
            Work::Range(index, body) => {
                let end = self.pop().int();
                let start = self.pop().int();
                let locals = self.frame().locals.len();
                self.work
                    .push(Work::Loop(loops::range(index, start, end, body, locals)));
            }
            Work::Loop(pass) => {
                let decided = matches!(pass, Pass::Decide { .. }).then(|| self.pop().bool());
                match loops::step(pass, decided) {
                    loops::Step::Test(test, decide) => {
                        self.work.push(Work::Loop(decide));
                        self.work.push(Work::Eval(test));
                    }
                    loops::Step::Run {
                        bind,
                        body,
                        locals,
                        again,
                    } => {
                        self.taken.passes += 1;
                        self.work.push(Work::Loop(again));
                        self.work.push(Work::Scope(locals));
                        self.statements(&body);
                        if let Some((index, value)) = bind {
                            self.frame().locals.push((index, Some(value)));
                        }
                    }
                    loops::Step::Done { empty } => self.taken.empty_loops += usize::from(empty),
                }
            }
        }
        true
    }

    fn run(&mut self, statement: Stmt) {
        match statement {
            Stmt::Let(name, value) | Stmt::Var(name, value) => {
                self.work.push(Work::Bind(name));
                self.work.push(Work::Eval(value));
            }
            Stmt::Assign(name, value) => {
                self.work.push(Work::Store(name));
                self.work.push(Work::Eval(value));
            }
            Stmt::AddAssign(name, value) => {
                self.work.push(Work::Store(name.clone()));
                self.work.push(Work::Binary(Op::Add));
                self.work.push(Work::Eval(value));
                self.work.push(Work::Eval(Expr::Local(name)));
            }
            Stmt::Print(label, value) => {
                self.work.push(Work::Print(label));
                self.work.push(Work::Eval(value));
            }
            Stmt::If(test, yes, no) => {
                self.work.push(Work::Branch(yes, no));
                self.work.push(Work::Eval(test));
            }
            Stmt::Loop(form) => {
                let locals = self.frame().locals.len();
                match loops::begin(&form, locals) {
                    Begin::Range {
                        start,
                        end,
                        index,
                        body,
                    } => {
                        self.work.push(Work::Range(index, body));
                        self.work.push(Work::Eval(end));
                        self.work.push(Work::Eval(start));
                    }
                    Begin::Pass(pass) => self.work.push(Work::Loop(pass)),
                }
            }
            Stmt::Break => self.leave_pass(false),
            Stmt::Continue => self.leave_pass(true),
            Stmt::Return(value) => {
                self.work.push(Work::Return);
                self.work.push(Work::Eval(value));
            }
        }
    }

    fn eval(&mut self, expr: Expr) {
        match expr {
            Expr::Int(value) => self.values.push(Value::Int(value)),
            Expr::Local(name) => {
                let value = self.frame().read(&name);
                self.values.push(Value::Int(value));
            }
            Expr::Add(left, right) => self.binary(Op::Add, *left, *right),
            Expr::Sub(left, right) => self.binary(Op::Sub, *left, *right),
            Expr::Less(left, right) => self.binary(Op::Less, *left, *right),
            Expr::Equal(left, right) => self.binary(Op::Equal, *left, *right),
            Expr::Call(callee, arguments) => {
                self.work.push(Work::Enter(callee, arguments.clone()));
                for argument in arguments.into_iter().rev() {
                    if let Arg::Value(value) = argument {
                        self.work.push(Work::Eval(value));
                    }
                }
            }
        }
    }

    fn binary(&mut self, op: Op, left: Expr, right: Expr) {
        self.work.push(Work::Binary(op));
        self.work.push(Work::Eval(right));
        self.work.push(Work::Eval(left));
    }

    /// `[R-CALL]`: the value arguments are values, evaluated before any
    /// access begins; take each `inout` place left to right, leaving a hole,
    /// and run the callee in a frame of its own.
    fn enter(&mut self, callee: usize, arguments: &[Arg]) {
        let function = &self.program.functions[callee];
        for argument in arguments {
            if let Arg::Value(value) = argument
                && arguments
                    .iter()
                    .any(|other| matches!(other, Arg::Place(place) if reads(value, place)))
            {
                self.taken.place_reads += 1;
            }
        }
        let given = arguments
            .iter()
            .filter(|argument| matches!(argument, Arg::Value(_)))
            .count();
        let mut values: Vec<i64> = (0..given).map(|_| self.pop().int()).collect();
        values.reverse();
        let mut values = values.into_iter();
        let mut locals = Vec::new();
        let mut writeback = Vec::new();
        for (param, argument) in function.params.iter().zip(arguments) {
            let value = match argument {
                Arg::Value(_) => values.next().expect("a value argument"),
                Arg::Place(place) => {
                    assert!(param.inout, "`&{place}` meets an `inout` parameter");
                    let caller = self.frame();
                    let taken = caller.read(place);
                    caller.write(place, None);
                    writeback.push((param.name.clone(), place.clone()));
                    taken
                }
            };
            locals.push((param.name.clone(), Some(value)));
        }
        self.frames.push(Frame { locals });
        self.taken.calls += 1;
        self.taken.deepest = self.taken.deepest.max(self.frames.len() - 1);
        self.work.push(Work::Exit(writeback));
        self.work.push(Work::Eval(function.result.clone()));
        self.statements(&function.body);
    }
}

fn reads(expr: &Expr, name: &str) -> bool {
    match expr {
        Expr::Int(_) => false,
        Expr::Local(local) => local == name,
        Expr::Add(left, right)
        | Expr::Sub(left, right)
        | Expr::Less(left, right)
        | Expr::Equal(left, right) => reads(left, name) || reads(right, name),
        Expr::Call(_, arguments) => arguments.iter().any(|argument| match argument {
            Arg::Value(value) => reads(value, name),
            Arg::Place(place) => place == name,
        }),
    }
}

/// What `main` prints, computed by the machine alone, and the transitions it
/// took.
pub(crate) fn evaluate(program: &Program) -> Observation {
    let mut machine = Machine {
        program,
        work: Vec::new(),
        values: Vec::new(),
        frames: vec![Frame { locals: Vec::new() }],
        output: String::new(),
        taken: Taken::default(),
    };
    machine.statements(&program.main);
    while machine.step() {}
    assert!(machine.values.is_empty(), "every operand is consumed");
    Observation {
        output: machine.output,
        taken: machine.taken,
    }
}

/// splitmix64, so a case is its seed; the reference keeps its own.
struct Draw(u64);

impl Draw {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % n
    }
}

fn local(name: &str) -> Expr {
    Expr::Local(name.to_string())
}

fn equal(left: Expr, right: Expr) -> Expr {
    Expr::Equal(Box::new(left), Box::new(right))
}

/// The programs the oracle runs, one per seed.
pub(crate) const PROGRAMS: u64 = 96;

/// The function every program declares first, `f0(event, value)`: it prints
/// `e:event` and answers `value`, so when an operand is evaluated is part of
/// what a program prints.
fn note() -> Function {
    Function {
        params: vec![
            Param {
                name: "event".to_string(),
                inout: false,
            },
            Param {
                name: "value".to_string(),
                inout: false,
            },
        ],
        body: vec![Stmt::Print('e', local("event"))],
        result: local("value"),
    }
}

/// Writes one program inside the admitted subset: functions over `Int` that
/// call only functions declared before them, each with one loop of at most
/// three passes, so every program ends and no sum leaves a small range.
struct Writer {
    draw: Draw,
    events: i64,
}

impl Writer {
    fn note(&mut self, value: Expr) -> Expr {
        self.events += 1;
        Expr::Call(
            0,
            vec![Arg::Value(Expr::Int(self.events)), Arg::Value(value)],
        )
    }

    fn function(&mut self, k: usize, before: &[Function]) -> Function {
        let (a, s) = (format!("a{k}"), format!("s{k}"));
        let mut params = vec![Param {
            name: a.clone(),
            inout: false,
        }];
        let mut start = local(&a);
        if self.draw.below(2) == 0 {
            let b = format!("b{k}");
            start = Expr::Add(Box::new(start), Box::new(local(&b)));
            params.push(Param {
                name: b,
                inout: false,
            });
        }
        let x = (self.draw.below(2) == 0).then(|| format!("x{k}"));
        if let Some(x) = &x {
            params.push(Param {
                name: x.clone(),
                inout: true,
            });
        }
        let mut body = vec![
            Stmt::Print('v', self.note(local(&a))),
            Stmt::Var(s.clone(), start),
        ];
        body.extend(self.accumulate(k, &s, before));
        if let Some(x) = x {
            body.push(Stmt::AddAssign(x, local(&s)));
        }
        Function {
            params,
            body,
            result: local(&s),
        }
    }

    /// A `for` or a `while` adding its counter into `s`, sometimes leaving
    /// its pass or the function early, and sometimes calling a function
    /// declared before this one.
    fn accumulate(&mut self, k: usize, s: &str, before: &[Function]) -> Vec<Stmt> {
        if self.draw.below(2) == 0 {
            let i = format!("i{k}");
            let end = self.draw.below(4) as i64;
            let mut body = vec![Stmt::AddAssign(s.to_string(), local(&i))];
            body.extend(self.leave(s, &i));
            body.extend(self.call(k, s, &i, before));
            let start = self.note(Expr::Int(0));
            let end = self.note(Expr::Int(end));
            vec![Stmt::Loop(Loop::For {
                index: i,
                start,
                end,
                body,
            })]
        } else {
            let w = format!("w{k}");
            let passes = Expr::Int(self.draw.below(4) as i64);
            let mut body = vec![
                Stmt::Assign(
                    w.clone(),
                    Expr::Sub(Box::new(local(&w)), Box::new(Expr::Int(1))),
                ),
                Stmt::AddAssign(s.to_string(), local(&w)),
            ];
            body.extend(self.leave(s, &w));
            body.extend(self.call(k, s, &w, before));
            let test = Expr::Less(Box::new(self.note(Expr::Int(0))), Box::new(local(&w)));
            vec![Stmt::Var(w, passes), Stmt::Loop(Loop::While { test, body })]
        }
    }

    /// `if counter == c` around a `break`, a `continue` or a `return`, or
    /// nothing; the counter is sometimes read through `f0`.
    fn leave(&mut self, s: &str, counter: &str) -> Vec<Stmt> {
        let c = Expr::Int(self.draw.below(3) as i64);
        let read = if self.draw.below(2) == 0 {
            self.note(local(counter))
        } else {
            local(counter)
        };
        let exit = match self.draw.below(4) {
            0 => Stmt::Break,
            1 => Stmt::Continue,
            2 => Stmt::Return(local(s)),
            _ => return Vec::new(),
        };
        vec![Stmt::If(equal(read, c), vec![exit], Vec::new())]
    }

    /// Sometimes `let r = fj(...)` and `s += r`, for a generated function
    /// `fj` declared before this one: its value arguments read the counter or
    /// `s` through `f0`, and its `inout` parameter, if any, takes `&s`.
    fn call(&mut self, k: usize, s: &str, counter: &str, before: &[Function]) -> Vec<Stmt> {
        if before.len() < 2 || self.draw.below(3) == 0 {
            return Vec::new();
        }
        let callee = 1 + self.draw.below(before.len() as u64 - 1) as usize;
        let arguments = before[callee]
            .params
            .iter()
            .map(|param| {
                if param.inout {
                    Arg::Place(s.to_string())
                } else if self.draw.below(3) == 0 {
                    Arg::Value(self.note(local(s)))
                } else {
                    Arg::Value(self.note(local(counter)))
                }
            })
            .collect();
        let r = format!("r{k}");
        vec![
            Stmt::Let(r.clone(), Expr::Call(callee, arguments)),
            Stmt::AddAssign(s.to_string(), local(&r)),
        ]
    }

    /// Two calls of generated functions, the last declared first, each
    /// result printed with the `inout` argument it wrote back.
    fn main(&mut self, functions: &[Function]) -> Vec<Stmt> {
        let mut out = Vec::new();
        let last = functions.len() - 1;
        for n in 0..2 {
            let callee = if n == 0 {
                last
            } else {
                1 + self.draw.below(last as u64) as usize
            };
            let y = format!("y{n}");
            let initial = Expr::Int(self.draw.below(10) as i64);
            let written = functions[callee].params.iter().any(|param| param.inout);
            out.push(if written {
                Stmt::Var(y.clone(), initial)
            } else {
                Stmt::Let(y.clone(), initial)
            });
            let mut arguments = Vec::new();
            for param in &functions[callee].params {
                arguments.push(if param.inout {
                    Arg::Place(y.clone())
                } else {
                    let value = Expr::Int(self.draw.below(10) as i64);
                    Arg::Value(self.note(value))
                });
            }
            let t = format!("t{n}");
            out.push(Stmt::Let(t.clone(), Expr::Call(callee, arguments)));
            out.push(Stmt::Print('v', local(&t)));
            out.push(Stmt::Print('v', local(&y)));
        }
        out
    }
}

/// The program of one seed.
pub(crate) fn program(seed: u64) -> Program {
    let mut writer = Writer {
        draw: Draw(0xC023_100B_0000 + seed),
        events: 0,
    };
    let mut functions = vec![note()];
    for k in 1..=2 + writer.draw.below(3) as usize {
        let function = writer.function(k, &functions);
        functions.push(function);
    }
    let main = writer.main(&functions);
    Program { functions, main }
}

#[test]
fn the_machine_matches_a_hand_calculated_program() {
    let call = |callee, arguments| Expr::Call(callee, arguments);
    let noted = |event, value| call(0, vec![Arg::Value(Expr::Int(event)), Arg::Value(value)]);
    let param = |name: &str, inout| Param {
        name: name.to_string(),
        inout,
    };
    // f1(a1, x1: inout): a `for` over 0..3 that continues at 1.
    let f1 = Function {
        params: vec![param("a1", false), param("x1", true)],
        body: vec![
            Stmt::Print('v', noted(1, local("a1"))),
            Stmt::Var("s1".to_string(), local("a1")),
            Stmt::Loop(Loop::For {
                index: "i1".to_string(),
                start: noted(2, Expr::Int(0)),
                end: noted(3, Expr::Int(3)),
                body: vec![
                    Stmt::AddAssign("s1".to_string(), local("i1")),
                    Stmt::If(
                        equal(local("i1"), Expr::Int(1)),
                        vec![Stmt::Continue],
                        Vec::new(),
                    ),
                    Stmt::AddAssign("x1".to_string(), local("i1")),
                ],
            }),
            Stmt::AddAssign("x1".to_string(), local("s1")),
        ],
        result: local("s1"),
    };
    // f2(a2): a `while` from 3 that returns from its second pass.
    let f2 = Function {
        params: vec![param("a2", false)],
        body: vec![
            Stmt::Var("w2".to_string(), Expr::Int(3)),
            Stmt::Var("s2".to_string(), local("a2")),
            Stmt::Loop(Loop::While {
                test: Expr::Less(Box::new(noted(5, Expr::Int(0))), Box::new(local("w2"))),
                body: vec![
                    Stmt::Assign(
                        "w2".to_string(),
                        Expr::Sub(Box::new(local("w2")), Box::new(Expr::Int(1))),
                    ),
                    Stmt::AddAssign("s2".to_string(), local("w2")),
                    Stmt::If(
                        equal(local("w2"), Expr::Int(1)),
                        vec![Stmt::Return(local("s2"))],
                        Vec::new(),
                    ),
                ],
            }),
        ],
        result: local("s2"),
    };
    let program = Program {
        functions: vec![note(), f1, f2],
        main: vec![
            Stmt::Var("y0".to_string(), Expr::Int(5)),
            Stmt::Let(
                "t0".to_string(),
                call(
                    1,
                    vec![
                        Arg::Value(noted(4, Expr::Int(10))),
                        Arg::Place("y0".to_string()),
                    ],
                ),
            ),
            Stmt::Print('v', local("t0")),
            Stmt::Print('v', local("y0")),
            Stmt::Let("t1".to_string(), call(2, vec![Arg::Value(Expr::Int(1))])),
            Stmt::Print('v', local("t1")),
        ],
    };
    // f1: s1 = 10, then 10, 11 (continue), 13; x1 = 5 + 0 + 2 + 13 = 20.
    // f2: w2 = 2, s2 = 3; w2 = 1, s2 = 4, returned from the second pass.
    assert_eq!(
        evaluate(&program),
        Observation {
            output: "e:4\ne:1\nv:10\ne:2\ne:3\nv:13\nv:20\ne:5\ne:5\nv:4\n".to_string(),
            taken: Taken {
                calls: 8,
                deepest: 2,
                writebacks: 1,
                place_reads: 0,
                passes: 5,
                empty_loops: 0,
                breaks: 0,
                continues: 1,
                loop_returns: 1,
            },
        }
    );
}
