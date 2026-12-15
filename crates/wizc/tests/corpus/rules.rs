use super::*;

pub(super) const UNSUPPORTED_NATIVE: &[Rule] = if cfg!(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)) {
    &[]
} else {
    &[Rule::GEvidence, Rule::RDirty]
};

macro_rules! core_rules {
    ($rules:ident, $named:ident, $ty:ty, { $($pattern:pat => [$($rule:ident),+]),+ $(,)? }) => {
        fn $rules(value: &$ty) -> &'static [Rule] {
            match value {
                $($pattern => &[$(Rule::$rule),+]),+
            }
        }

        const $named: &[Rule] = &[$($(Rule::$rule),+),+];
    };
}

core_rules!(item_rules, ITEM_RULES, Item, {
    Item::Import(..) => [EProgram],
    Item::Struct(..) | Item::Enum(..) => [EProgram, STraits],
    Item::Fn(..) => [EProgram, SUses, RCall],
    Item::Const(..) => [EProgram, RConst],
    Item::Test(..) => [EProgram, ERoot],
    Item::Effect(..) => [EProgram, GSummary],
    Item::Interface(..) => [EProgram, SConform],
    Item::Conform(..) => [SConform, SEntail, ERequire],
    Item::Foreign(ForeignDef { kind: Binding, .. }) => [SBinding, PNative],
    Item::Foreign(ForeignDef { kind: Component, .. }) => [SComponent, PComponent],
});

core_rules!(member_rules, MEMBER_RULES, MemberKind, {
    MemberKind::Fn => [GEvidence],
    MemberKind::Import => [SComponent, PComponent],
    MemberKind::Resource => [SComponent],
});

core_rules!(expr_rules, EXPR_RULES, ExprKind, {
    ExprKind::Missing(..) | ExprKind::Hole => [EExpr, SMark],
    ExprKind::Break | ExprKind::Continue | ExprKind::Return(..) => [EExpr, RControl],
    ExprKind::Int(..) | ExprKind::Float(..) | ExprKind::Bool(..) => [EExpr, SValue],
    ExprKind::Str(..) => [EExpr, ESugar, PPure],
    ExprKind::Name(..) | ExprKind::Field { .. } => [EExpr, EPlace],
    ExprKind::MethodCall { .. } => [EExpr, ESugar, SCall, RCall],
    ExprKind::Call { .. } => [EExpr, SCall, RCall],
    ExprKind::Index { .. } => [EExpr, EPlace, PPure],
    ExprKind::Range { .. } | ExprKind::Chain { .. } => [EExpr],
    ExprKind::Unary { .. } | ExprKind::Binary { .. } => [EExpr],
    ExprKind::If { .. } => [EExpr, SControl, RControl],
    ExprKind::Match { .. } => [EExpr],
    ExprKind::Block(..) => [EExpr, RClean],
    ExprKind::Closure { .. } => [EExpr, SClosure],
    ExprKind::Try(..) => [EExpr, SEntail],
    ExprKind::Spawn(..) => [EExpr, SSpawn, RSpawn],
    ExprKind::Scope { .. } => [EExpr, SScope, RScope],
    ExprKind::Supervise { .. } => [EExpr, SSupervise, RSupervise],
    ExprKind::List(..) | ExprKind::Tuple(..) => [EExpr, ESugar],
    ExprKind::MapLit(..) => [EExpr, RMap],
});

core_rules!(str_part_rules, STR_PART_RULES, StrPart, {
    StrPart::Text(..) => [SValue],
    StrPart::Hole { format: None, .. } => [PPure, STraits],
    StrPart::Hole { format: Some(..), .. } => [ESugar, PPure],
});

core_rules!(align_rules, ALIGN_RULES, Align, {
    Align::Left | Align::Right | Align::Center => [ESugar, PPure],
});

core_rules!(fmt_kind_rules, FMT_KIND_RULES, FmtKind, {
    FmtKind::HexLower
    | FmtKind::HexUpper
    | FmtKind::Binary
    | FmtKind::Scientific
    | FmtKind::Percent => [ESugar, PPure],
});

core_rules!(match_source_rules, MATCH_SOURCE_RULES, MatchSource, {
    MatchSource::Match | MatchSource::IfLet { .. } => [GPattern, SControl, RControl],
    MatchSource::WhileLet => [EStmt, GPattern, RControl],
});

core_rules!(unop_rules, UNOP_RULES, UnOp, {
    UnOp::Neg | UnOp::Not | UnOp::BitNot => [EExpr, PPure],
});

core_rules!(binop_rules, BINOP_RULES, BinOp, {
    BinOp::Add
    | BinOp::Sub
    | BinOp::Mul
    | BinOp::Div
    | BinOp::Rem
    | BinOp::BitAnd
    | BinOp::BitOr
    | BinOp::BitXor
    | BinOp::Shl
    | BinOp::Shr
    | BinOp::Eq
    | BinOp::Ne
    | BinOp::Lt
    | BinOp::Le
    | BinOp::Gt
    | BinOp::Ge => [EExpr, PPure],
    BinOp::And | BinOp::Or => [EExpr, SControl, RControl],
    BinOp::OrElse => [EExpr, GPattern, SControl, RControl],
});

core_rules!(stmt_rules, STMT_RULES, StmtKind, {
    StmtKind::RejectedFunction(..) => [EStmt, SMark],
    StmtKind::Let { .. } | StmtKind::Assign { .. } => [EStmt, SBind],
    StmtKind::Expr(..) | StmtKind::Assert { .. } => [EStmt],
    StmtKind::Loop(LoopKind::Iter { .. }) => [EStmt, SControl, RControl],
    StmtKind::Loop(LoopKind::While { .. } | LoopKind::Infinite { .. }) => [EStmt, RControl],
});

core_rules!(pat_rules, PAT_RULES, PatKind, {
    PatKind::Missing(..) => [EPattern, SMark],
    PatKind::Wildcard(..)
    | PatKind::Path { .. }
    | PatKind::Tuple(..)
    | PatKind::LitInt(..)
    | PatKind::LitBool(..)
    | PatKind::LitStr(..)
    | PatKind::Range { .. }
    | PatKind::Or(..) => [EPattern, GPattern],
});

core_rules!(type_rules, TYPE_RULES, TypeRefKind, {
    TypeRefKind::Missing => [EType, SMark],
    TypeRefKind::Path { .. }
    | TypeRefKind::Tuple(..)
    | TypeRefKind::Optional(..) => [EType, GType],
    TypeRefKind::Fn { .. } => [EType, GType, SClosure],
});

pub(super) fn rules_written(module: &ast::Module) -> BTreeSet<Rule> {
    let mut rules = BTreeSet::new();
    for item in module.written_items() {
        rules.extend(item_rules(item));
        if let Item::Foreign(foreign) = item {
            for member in &foreign.members {
                rules.extend(member_rules(&member.kind));
                for method in &member.methods {
                    rules.extend(member_rules(&method.kind));
                }
            }
        }
    }
    for expr in module
        .exprs
        .iter()
        .enumerate()
        .filter(|(at, _)| !module.is_generated_expr(wizir::ids::ExprId(*at as u32)))
        .map(|(_, expr)| expr)
    {
        rules.extend(expr_rules(&expr.kind));
        match &expr.kind {
            ExprKind::Block(block) => {
                for statement in &block.statements {
                    rules.extend(stmt_rules(&statement.kind));
                    if let StmtKind::Assign { op: Some(op), .. } = &statement.kind {
                        rules.extend(binop_rules(op));
                    }
                }
            }
            ExprKind::Str(parts) => {
                for part in parts {
                    rules.extend(str_part_rules(part));
                    if let StrPart::Hole {
                        format: Some(spec), ..
                    } = part
                    {
                        rules.extend(spec.align.iter().flat_map(align_rules));
                        rules.extend(spec.kind.iter().flat_map(fmt_kind_rules));
                    }
                }
            }
            ExprKind::Unary { op, .. } => rules.extend(unop_rules(op)),
            ExprKind::Binary { op, .. } => rules.extend(binop_rules(op)),
            ExprKind::Chain { ops, .. } => rules.extend(ops.iter().flat_map(binop_rules)),
            ExprKind::Match { source, .. } => rules.extend(match_source_rules(source)),
            _ => {}
        }
    }
    for pat in module
        .pats
        .iter()
        .enumerate()
        .filter(|(at, _)| !module.is_generated_pat(wizir::ids::PatId(*at as u32)))
        .map(|(_, pat)| pat)
    {
        rules.extend(pat_rules(&pat.kind));
    }
    for ty in module
        .types
        .iter()
        .enumerate()
        .filter(|(at, _)| !module.is_generated_type(ast::TypeId(*at as u32)))
        .map(|(_, ty)| ty)
    {
        rules.extend(type_rules(&ty.kind));
    }
    rules
}

pub(super) fn match_named() -> Vec<Rule> {
    [
        ITEM_RULES,
        MEMBER_RULES,
        EXPR_RULES,
        STR_PART_RULES,
        ALIGN_RULES,
        FMT_KIND_RULES,
        MATCH_SOURCE_RULES,
        UNOP_RULES,
        BINOP_RULES,
        STMT_RULES,
        PAT_RULES,
        TYPE_RULES,
    ]
    .concat()
}
