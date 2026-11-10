use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use wizc::ast::{ExprKind, Item, LoopKind, PatKind, StmtKind, TypeRefKind};

macro_rules! surface_map {
    ($matcher:ident, $ty:ty, $keys:ident, { $($pattern:pat => $key:literal),+ $(,)? }) => {
        fn $matcher(value: &$ty) -> &'static str {
            match value {
                $($pattern => $key),+
            }
        }

        const $keys: &[&str] = &[$($key),+];
    };
}

surface_map!(item_key, Item, ITEM_KEYS, {
    Item::Import(..) => "item.import",
    Item::Struct(..) => "item.struct",
    Item::Enum(..) => "item.enum",
    Item::Fn(..) => "item.function",
    Item::Const(..) => "item.constant",
    Item::Test(..) => "item.test",
    Item::Effect(..) => "item.effect",
    Item::Interface(..) => "item.interface",
    Item::Conform(..) => "item.conformance",
    Item::Foreign(..) => "item.foreign",
});

surface_map!(expr_key, ExprKind, EXPR_KEYS, {
    ExprKind::Missing(_) => "expr.missing",
    ExprKind::Hole => "expr.hole",
    ExprKind::Break => "expr.break",
    ExprKind::Continue => "expr.continue",
    ExprKind::Return(..) => "expr.return",
    ExprKind::Int(..) => "expr.int",
    ExprKind::Float(..) => "expr.float",
    ExprKind::Bool(..) => "expr.bool",
    ExprKind::Str(..) => "expr.string",
    ExprKind::Name(..) => "expr.name",
    ExprKind::Field { .. } => "expr.field",
    ExprKind::MethodCall { .. } => "expr.method_call",
    ExprKind::Call { .. } => "expr.call",
    ExprKind::Index { .. } => "expr.index",
    ExprKind::Range { .. } => "expr.range",
    ExprKind::Unary { .. } => "expr.unary",
    ExprKind::Binary { .. } => "expr.binary",
    ExprKind::Chain { .. } => "expr.chain",
    ExprKind::If { .. } => "expr.if",
    ExprKind::Match { .. } => "expr.match",
    ExprKind::Block(..) => "expr.block",
    ExprKind::Closure { .. } => "expr.closure",
    ExprKind::Try(..) => "expr.try",
    ExprKind::Spawn(..) => "expr.spawn",
    ExprKind::Scope { .. } => "expr.scope",
    ExprKind::Supervise { .. } => "expr.supervise",
    ExprKind::List(..) => "expr.list",
    ExprKind::MapLit(..) => "expr.map",
    ExprKind::Tuple(..) => "expr.tuple",
});

surface_map!(statement_key, StmtKind, STMT_KEYS, {
    StmtKind::Let { .. } => "stmt.let",
    StmtKind::Assign { .. } => "stmt.assign",
    StmtKind::Expr(..) => "stmt.expr",
    StmtKind::Loop(..) => "stmt.loop",
    StmtKind::Assert { .. } => "stmt.assert",
    StmtKind::RejectedFunction(..) => "stmt.rejected_function",
});

surface_map!(loop_key, LoopKind, LOOP_KEYS, {
    LoopKind::Iter { .. } => "loop.iter",
    LoopKind::While { .. } => "loop.while",
    LoopKind::Infinite { .. } => "loop.infinite",
});

surface_map!(pattern_key, PatKind, PATTERN_KEYS, {
    PatKind::Missing(..) => "pat.missing",
    PatKind::Wildcard(..) => "pat.wildcard",
    PatKind::Path { .. } => "pat.path",
    PatKind::Tuple(..) => "pat.tuple",
    PatKind::LitInt(..) => "pat.int",
    PatKind::LitBool(..) => "pat.bool",
    PatKind::LitStr(..) => "pat.string",
    PatKind::Range { .. } => "pat.range",
    PatKind::Or(..) => "pat.or",
});

surface_map!(type_key, TypeRefKind, TYPE_KEYS, {
    TypeRefKind::Missing => "type.missing",
    TypeRefKind::Path { .. } => "type.path",
    TypeRefKind::Tuple(..) => "type.tuple",
    TypeRefKind::Optional(..) => "type.optional",
    TypeRefKind::Fn { .. } => "type.function",
});

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn section<'document>(
    document: &'document str,
    heading: &str,
    next: Option<&str>,
) -> &'document str {
    let start = document
        .find(heading)
        .unwrap_or_else(|| panic!("missing section {heading}"));
    let rest = &document[start + heading.len()..];
    next.and_then(|next| rest.find(next).map(|end| &rest[..end]))
        .unwrap_or(rest)
}

fn cells(line: &str) -> Vec<&str> {
    line.trim_matches('|').split('|').map(str::trim).collect()
}

fn code_spans(cell: &str) -> Vec<&str> {
    cell.split('`')
        .enumerate()
        .filter_map(|(index, part)| (index % 2 == 1).then_some(part))
        .collect()
}

fn rows(section: &str) -> impl Iterator<Item = Vec<&str>> {
    section
        .lines()
        .filter(|line| line.starts_with("| `"))
        .map(cells)
}

fn rule_definitions(core: &str) -> BTreeSet<&str> {
    core.lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let rest = line.strip_prefix("`[")?;
            let end = rest.find("]`")?;
            let rule = &rest[..end];
            rule.contains('-').then_some(rule)
        })
        .collect()
}

fn fixture_paths(index: &str) -> BTreeSet<&str> {
    index
        .split('`')
        .enumerate()
        .filter_map(|(position, part)| {
            (position % 2 == 1
                && std::path::Path::new(part)
                    .extension()
                    .is_some_and(|extension| extension == "rs" || extension == "wzi"))
            .then_some(part)
        })
        .collect()
}

#[test]
fn every_core_rule_is_indexed_exactly_once() {
    let root = root();
    let core = std::fs::read_to_string(root.join("docs/formal/core.md")).expect("Core relation");
    let index =
        std::fs::read_to_string(root.join("docs/formal/core-index.md")).expect("Core index");
    let indexed_section = section(&index, "## Rules", Some("## Shipped surface coverage"));
    let mut indexed = BTreeMap::new();
    for row in rows(indexed_section) {
        assert_eq!(row.len(), 3, "malformed rule row: {row:?}");
        let rule = code_spans(row[0])
            .into_iter()
            .next()
            .expect("rule cell has an identifier");
        assert!(
            indexed.insert(rule, row).is_none(),
            "duplicate Core index row for {rule}"
        );
    }

    let defined = rule_definitions(&core);
    let indexed: BTreeSet<_> = indexed.keys().copied().collect();
    assert_eq!(defined, indexed, "Core definitions and rule index differ");
}

#[test]
fn indexed_rules_and_fixtures_exist() {
    let root = root();
    let core = std::fs::read_to_string(root.join("docs/formal/core.md")).expect("Core relation");
    let index =
        std::fs::read_to_string(root.join("docs/formal/core-index.md")).expect("Core index");
    let defined = rule_definitions(&core);

    for rule in index.split('`').enumerate().filter_map(|(position, part)| {
        (position % 2 == 1
            && part.contains('-')
            && part
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte == b'-'))
        .then_some(part)
    }) {
        assert!(defined.contains(rule), "indexed rule {rule} is not defined");
    }
    for fixture in fixture_paths(&index) {
        assert!(
            root.join(fixture).is_file(),
            "missing Core fixture {fixture}"
        );
    }
}

#[test]
fn every_lowered_surface_variant_is_indexed() {
    let root = root();
    let index =
        std::fs::read_to_string(root.join("docs/formal/core-index.md")).expect("Core index");
    let surface = section(
        &index,
        "## Shipped surface coverage",
        Some("## Specified propositions"),
    );
    let indexed: BTreeSet<_> = rows(surface)
        .map(|row| {
            assert_eq!(row.len(), 3, "malformed surface row: {row:?}");
            code_spans(row[0])
                .into_iter()
                .next()
                .expect("surface row has a key")
        })
        .collect();

    let expected: BTreeSet<_> = ITEM_KEYS
        .iter()
        .chain(EXPR_KEYS)
        .chain(STMT_KEYS)
        .chain(LOOP_KEYS)
        .chain(PATTERN_KEYS)
        .chain(TYPE_KEYS)
        .copied()
        .collect();
    assert_eq!(indexed, expected, "lowered surface and Core index differ");

    let _: fn(&Item) -> &'static str = item_key;
    let _: fn(&ExprKind) -> &'static str = expr_key;
    let _: fn(&StmtKind) -> &'static str = statement_key;
    let _: fn(&LoopKind) -> &'static str = loop_key;
    let _: fn(&PatKind) -> &'static str = pattern_key;
    let _: fn(&TypeRefKind) -> &'static str = type_key;
}

#[test]
fn every_lowered_surface_key_names_an_elaboration_rule() {
    let root = root();
    let core = std::fs::read_to_string(root.join("docs/formal/core.md")).expect("Core relation");
    let index =
        std::fs::read_to_string(root.join("docs/formal/core-index.md")).expect("Core index");
    let elaboration = rule_definitions(section(
        &core,
        "## 4. Total surface elaboration",
        Some("## 5. "),
    ));
    assert!(
        elaboration.contains("E-EXPR"),
        "elaboration section moved: {elaboration:?}"
    );
    let surface = section(
        &index,
        "## Shipped surface coverage",
        Some("## Specified propositions"),
    );
    for row in rows(surface) {
        let key = code_spans(row[0])
            .into_iter()
            .next()
            .expect("surface row has a key");
        assert!(
            code_spans(row[1])
                .iter()
                .any(|rule| elaboration.contains(rule)),
            "{key} names no rule of Core's total surface elaboration"
        );
    }
}

#[test]
fn every_stated_property_has_specified_evidence() {
    let root = root();
    let index =
        std::fs::read_to_string(root.join("docs/formal/core-index.md")).expect("Core index");
    let propositions = section(&index, "## Specified propositions", None);
    let mut found = BTreeSet::new();
    for row in rows(propositions) {
        assert_eq!(row.len(), 4, "malformed proposition row: {row:?}");
        let property = code_spans(row[0])
            .into_iter()
            .next()
            .expect("property row has an identifier");
        let evidence = code_spans(row[1])
            .into_iter()
            .next()
            .expect("property row has evidence");
        assert_eq!(evidence, "specified", "{property} has wrong evidence");
        assert!(
            !code_spans(row[2]).is_empty(),
            "{property} has no indexed rules"
        );
        assert!(!code_spans(row[3]).is_empty(), "{property} has no fixtures");
        assert!(found.insert(property), "duplicate property {property}");
    }
    let expected: BTreeSet<_> = (1..=7)
        .map(|number| match number {
            1 => "T1",
            2 => "T2",
            3 => "T3",
            4 => "T4",
            5 => "T5",
            6 => "T6",
            7 => "T7",
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(found, expected, "Core proposition set changed");
}
