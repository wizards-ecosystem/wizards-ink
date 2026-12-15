use std::fmt;

macro_rules! rules {
    ($($rule:ident = $id:literal),+ $(,)?) => {
        /// A rule of `docs/formal/core.md`, by the id the law writes in brackets.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
        pub enum Rule {
            $($rule),+
        }

        impl Rule {
            pub const ALL: &[Self] = &[$(Self::$rule),+];

            pub const fn id(self) -> &'static str {
                match self {
                    $(Self::$rule => $id),+
                }
            }
        }
    };
}

rules! {
    GProgram = "G-PROGRAM",
    GType = "G-TYPE",
    GSummary = "G-SUMMARY",
    GEvidence = "G-EVIDENCE",
    GPlace = "G-PLACE",
    GValue = "G-VALUE",
    GPattern = "G-PATTERN",
    GTerm = "G-TERM",
    GSignal = "G-SIGNAL",
    GMachine = "G-MACHINE",
    STraits = "S-TRAITS",
    SJudgment = "S-JUDGMENT",
    SValue = "S-VALUE",
    SBind = "S-BIND",
    SClose = "S-CLOSE",
    SControl = "S-CONTROL",
    SClosure = "S-CLOSURE",
    SCall = "S-CALL",
    SPrimitive = "S-PRIMITIVE",
    SSpawn = "S-SPAWN",
    SScope = "S-SCOPE",
    SSupervise = "S-SUPERVISE",
    SMark = "S-MARK",
    SConform = "S-CONFORM",
    SEntail = "S-ENTAIL",
    SDerive = "S-DERIVE",
    SBinding = "S-BINDING",
    SComponent = "S-COMPONENT",
    SUses = "S-USES",
    SAmbient = "S-AMBIENT",
    SFree = "S-FREE",
    SReads = "S-READS",
    SOverlap = "S-OVERLAP",
    SCleanupPlan = "S-CLEANUP-PLAN",
    PPure = "P-PURE",
    PBytes = "P-BYTES",
    PDriver = "P-DRIVER",
    PHost = "P-HOST",
    PNative = "P-NATIVE",
    PCap = "P-CAP",
    PComponent = "P-COMPONENT",
    PNet = "P-NET",
    PProcess = "P-PROCESS",
    PSecret = "P-SECRET",
    ERoot = "E-ROOT",
    EProgram = "E-PROGRAM",
    ERequire = "E-REQUIRE",
    EDerive = "E-DERIVE",
    EType = "E-TYPE",
    EPattern = "E-PATTERN",
    EPlace = "E-PLACE",
    EExpr = "E-EXPR",
    EStmt = "E-STMT",
    ESugar = "E-SUGAR",
    RContext = "R-CONTEXT",
    RLocal = "R-LOCAL",
    RMap = "R-MAP",
    RControl = "R-CONTROL",
    RCall = "R-CALL",
    RConst = "R-CONST",
    RClean = "R-CLEAN",
    RUnwind = "R-UNWIND",
    RDrop = "R-DROP",
    RSchedule = "R-SCHEDULE",
    RSpawn = "R-SPAWN",
    RJoin = "R-JOIN",
    RScope = "R-SCOPE",
    RChildFail = "R-CHILD-FAIL",
    RCancel = "R-CANCEL",
    RCancelTask = "R-CANCEL-TASK",
    RDeadlock = "R-DEADLOCK",
    RSupervise = "R-SUPERVISE",
    RDomainFail = "R-DOMAIN-FAIL",
    RRestart = "R-RESTART",
    RDirty = "R-DIRTY",
    RChannel = "R-CHANNEL",
    RSend = "R-SEND",
    RReceive = "R-RECEIVE",
    RCloseChannel = "R-CLOSE-CHANNEL",
    RTerminate = "R-TERMINATE",
    RMain = "R-MAIN",
}

/// The rules this oracle fires: its machine's transitions and its elaborator's rows.
pub const IMPLEMENTED: &[Rule] = &[
    Rule::GProgram,
    Rule::GType,
    Rule::GPlace,
    Rule::GValue,
    Rule::GPattern,
    Rule::GTerm,
    Rule::GSignal,
    Rule::GMachine,
    Rule::PPure,
    Rule::PBytes,
    Rule::PDriver,
    Rule::PHost,
    Rule::PCap,
    Rule::PNative,
    Rule::PComponent,
    Rule::PProcess,
    Rule::PNet,
    Rule::PSecret,
    Rule::SEntail,
    Rule::ERoot,
    Rule::EProgram,
    Rule::ERequire,
    Rule::EType,
    Rule::EPattern,
    Rule::EPlace,
    Rule::EExpr,
    Rule::EStmt,
    Rule::ESugar,
    Rule::RContext,
    Rule::RLocal,
    Rule::RMap,
    Rule::RControl,
    Rule::RCall,
    Rule::RConst,
    Rule::RClean,
    Rule::RUnwind,
    Rule::RDrop,
    Rule::RSchedule,
    Rule::RSpawn,
    Rule::RJoin,
    Rule::RScope,
    Rule::RChildFail,
    Rule::RCancel,
    Rule::RCancelTask,
    Rule::RDeadlock,
    Rule::RSupervise,
    Rule::RDomainFail,
    Rule::RRestart,
    Rule::RDirty,
    Rule::RChannel,
    Rule::RSend,
    Rule::RReceive,
    Rule::RCloseChannel,
    Rule::RTerminate,
    Rule::RMain,
];

impl Rule {
    pub const COUNT: usize = Self::ALL.len();

    pub fn named(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|rule| rule.id() == id)
    }

    /// A static `S-` rule, which the checker judges rather than any machine step.
    pub fn is_static(self) -> bool {
        self.id().starts_with("S-")
    }
}

impl fmt::Display for Rule {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.id())
    }
}
