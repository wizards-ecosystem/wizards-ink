use crate::api::{BindingOwnership, CleanupKind, FactState, Session, SuspensionState};
use crate::check::linear::{self, ObservedOwnership};
use crate::check::types::FnId;
use crate::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

const LEDGERS: &str = "resource Ledger {
    name: String
}

fn close(ledger: Ledger) uses io {
    match ledger {
        Ledger(name: name) => print(\"closing {name}\")
    }
}

fn archive(ledger: Ledger) uses io {
    close(ledger)
}

fn audit(kept: inout Ledger) -> Int uses io {
    let first = Ledger(name: \"first\")
    let second = Ledger(name: \"second\")
    archive(first)
    let count: Int = ???
    print(\"{kept.name} {second.name}\")
    count
}

fn main() uses io {
    var kept = Ledger(name: \"kept\")
    let _ = audit(&kept)
    close(kept)
}
";

fn session(source: &str) -> Session {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    session
}

#[test]
fn context_reports_ownership_cleanup_authority_and_suspension_at_the_hole() {
    let session = session(LEDGERS);
    assert!(
        !session.checked.has_errors(),
        "{:?}",
        session.diagnostics().unwrap()
    );
    let hole = LEDGERS.find("???").unwrap() as u32;
    let context = session.context_for("main.wzi", hole).unwrap().unwrap();
    assert_eq!(context.revision, 0);
    assert_eq!(context.ownership.state, FactState::Known);
    let owned: Vec<_> = context
        .ownership
        .bindings
        .iter()
        .map(|binding| {
            (
                binding.name.as_str(),
                binding.ty.as_str(),
                binding.ownership,
            )
        })
        .collect();
    assert_eq!(
        owned,
        [
            ("kept", "Ledger", BindingOwnership::Borrowed),
            ("first", "Ledger", BindingOwnership::Moved),
            ("second", "Ledger", BindingOwnership::Live),
        ]
    );
    assert_eq!(context.cleanup.state, FactState::Known);
    let cleanup: Vec<_> = context
        .cleanup
        .obligations
        .iter()
        .map(|obligation| (obligation.name.as_str(), obligation.cleanup))
        .collect();
    assert_eq!(cleanup, [("second", CleanupKind::Close)]);
    assert_eq!(
        context.authority.state,
        FactState::Unknown,
        "the hole leaves the enclosing summary a lower bound"
    );
    let summary = session
        .effects()
        .unwrap()
        .into_iter()
        .find(|row| row.function == "audit")
        .unwrap();
    assert_eq!(
        serde_json::to_value(&context.authority.origins).unwrap(),
        serde_json::to_value(&summary.origins).unwrap()
    );
    assert!(summary.unknown);
    assert!(!context.authority.origins.is_empty());
    assert_eq!(context.suspension.state, SuspensionState::Admissible);
}

#[test]
fn a_position_between_tokens_observes_before_its_statement_runs() {
    let gap = LEDGERS.replacen(
        "    archive(first)
",
        "    
    archive(first)
",
        1,
    );
    let session = session(&gap);
    let before = gap
        .find(
            "    
    archive(first)",
        )
        .unwrap() as u32
        + 4;
    let context = session.context_for("main.wzi", before).unwrap().unwrap();
    let first = context
        .ownership
        .bindings
        .iter()
        .find(|binding| binding.name == "first")
        .unwrap();
    assert_eq!(first.ownership, BindingOwnership::Live);
    assert_eq!(context.cleanup.obligations.len(), 2);
}

#[test]
fn marks_leave_ownership_and_cleanup_unknown_rather_than_absent() {
    let broken = LEDGERS.replacen("archive(first)", "archive(missing)", 1);
    let session = session(&broken);
    assert!(session.checked.has_errors());
    let hole = broken.find("???").unwrap() as u32;
    let context = session.context_for("main.wzi", hole).unwrap().unwrap();
    assert_eq!(context.ownership.state, FactState::Unknown);
    assert!(context.ownership.reason.is_some());
    assert!(context.ownership.bindings.is_empty());
    assert_eq!(context.cleanup.state, FactState::Unknown);
    assert_eq!(context.suspension.state, SuspensionState::Admissible);
    let json = serde_json::to_value(&context).unwrap();
    for field in [
        "revision",
        "authority",
        "cleanup",
        "ownership",
        "suspension",
    ] {
        assert!(json.get(field).is_some(), "{field}");
    }
}

#[test]
fn position_facts_stop_at_budget_and_cancellation() {
    let session = session(LEDGERS);
    let hole = LEDGERS.find("???").unwrap() as u32;
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert!(matches!(
        session.context_for_with_request(&cancelled, "main.wzi", hole),
        Err(CompilerError::Cancelled)
    ));
    let measured = CompilerRequest::new(CompilerProfile::default());
    let context = session
        .context_for_with_request(&measured, "main.wzi", hole)
        .unwrap()
        .unwrap();
    crate::api::RetireWithRequest::retire_with_request(context, &measured).unwrap();
    let work = measured.usage().work;
    let short = CompilerRequest::new(
        crate::compiler_control::CompilerLimits {
            work: work - 1,
            ..crate::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let refused = session
        .context_for_with_request(&short, "main.wzi", hole)
        .and_then(|context| match context {
            Some(context) => crate::api::RetireWithRequest::retire_with_request(context, &short),
            None => Ok(()),
        });
    assert!(matches!(refused, Err(CompilerError::BudgetExceeded { .. })));
}

const TYPED_HOLE_SITE: &str =
    include_str!("../../../../../../examples/site/diagnostics/typed_hole.wzi");

fn enclosing_function(session: &Session, index: usize, offset: u32) -> FnId {
    let ast = session.modules[index].ast();
    let (id, _) = session
        .checked
        .world
        .fns
        .iter()
        .enumerate()
        .filter(|(_, info)| info.module == crate::api::module_id(index))
        .map(|(id, info)| (id, ast.expr(info.body).span))
        .filter(|(_, body)| body.start < offset && offset <= body.end)
        .min_by_key(|(_, body)| body.end - body.start)
        .expect("a position inside a function body");
    FnId(id as u32)
}

/// `contextFor` at `offset` against the program it describes, which has a
/// `???` there (written, or inserted the way the query probes): the enclosing
/// function's row of the summary spine, and the linear checker's observation
/// of the hole, or a mark that leaves that observation incomplete. Returns
/// whether ownership was known.
fn assert_context_agrees(
    session: &Session,
    file: &str,
    offset: u32,
    reopen: impl Fn(String) -> Session,
) -> FactState {
    let at = format!("{file}@{offset}");
    let context = session
        .context_for(file, offset)
        .unwrap()
        .unwrap_or_else(|| panic!("{at}: not a value position"));
    let source = session.source(file).unwrap().unwrap();
    let (described, hole) = if source[offset as usize..].starts_with("???") {
        (reopen(source.to_string()), offset)
    } else {
        let at = offset as usize;
        (
            reopen(format!("{}???{}", &source[..at], &source[at..])),
            offset + 1,
        )
    };
    let index = described
        .modules
        .iter()
        .position(|module| module.path == file)
        .expect("an open file");
    let function = enclosing_function(&described, index, hole);
    let name = &described.checked.world.fns[function.0 as usize].name;
    let row = described
        .effects()
        .unwrap()
        .into_iter()
        .find(|row| row.module == described.modules[index].name && &row.function == name)
        .expect("a summary row");
    assert_eq!(
        serde_json::to_value(&context.authority.origins).unwrap(),
        serde_json::to_value(&row.origins).unwrap(),
        "{at}"
    );
    assert!(
        row.unknown,
        "{at}: a hole leaves its function's summary a lower bound"
    );
    assert_eq!(context.authority.state, FactState::Unknown, "{at}");
    if context.ownership.state == FactState::Unknown {
        assert_eq!(
            context.ownership.reason,
            Some(super::PROGRAM_ERRORS),
            "{at}"
        );
        assert!(context.ownership.bindings.is_empty(), "{at}");
        assert_eq!(context.cleanup.state, FactState::Unknown, "{at}");
        let marked = described
            .diagnostics()
            .unwrap()
            .into_iter()
            .any(|entry| entry.diagnostic.severity == crate::diagnostics::Severity::Error);
        assert!(
            marked,
            "{at}: unknown ownership names a mark the program has"
        );
        return FactState::Unknown;
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let observed = linear::observe(
        request.control(),
        &described.checked,
        described
            .modules
            .iter()
            .map(|module| (module.name.as_str(), module.ast())),
        linear::Definition::Function(function),
        hole,
    )
    .unwrap()
    .expect("the body reaches the hole");
    let written = &described.modules[index].source;
    let checked: Vec<_> = observed
        .iter()
        .map(|binding| {
            let ownership = match binding.ownership {
                ObservedOwnership::Live => BindingOwnership::Live,
                ObservedOwnership::PartiallyMoved => BindingOwnership::PartiallyMoved,
                ObservedOwnership::Moved => BindingOwnership::Moved,
                ObservedOwnership::MaybeMoved => BindingOwnership::MaybeMoved,
                ObservedOwnership::Borrowed => BindingOwnership::Borrowed,
            };
            let name = &written[binding.name.start as usize..binding.name.end as usize];
            (name.to_string(), ownership)
        })
        .collect();
    linear::retire_observation(request.control(), observed).unwrap();
    let projected: Vec<_> = context
        .ownership
        .bindings
        .iter()
        .map(|binding| (binding.name.clone(), binding.ownership))
        .collect();
    assert_eq!(projected, checked, "{at}");
    let obliged: Vec<_> = context
        .cleanup
        .obligations
        .iter()
        .map(|obligation| obligation.name.clone())
        .collect();
    let owned: Vec<_> = checked
        .into_iter()
        .filter(|(_, ownership)| {
            !matches!(
                ownership,
                BindingOwnership::Moved | BindingOwnership::Borrowed
            )
        })
        .map(|(name, _)| name)
        .collect();
    assert_eq!(obliged, owned, "{at}");
    FactState::Known
}

#[test]
fn context_agrees_with_the_summary_spine_and_the_linear_checker_on_the_typed_hole_site() {
    let session = session(TYPED_HOLE_SITE);
    let tail = "print(\"port {port}\")\n";
    for at in [
        TYPED_HOLE_SITE.find("???").unwrap(),
        TYPED_HOLE_SITE.find(tail).unwrap() + tail.len(),
    ] {
        let ownership = assert_context_agrees(&session, "main.wzi", at as u32, |source| {
            self::session(&source)
        });
        assert_eq!(ownership, FactState::Known);
    }
}

/// The rehearsal module whole, cut off where `prefixTypability` reads it,
/// and completed by that query's witness.
#[test]
fn context_agrees_with_the_summary_spine_and_the_linear_checker_on_the_truncated_rehearsal_module()
{
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../generated/selfhost");
    let project = Session::open_project(&root).unwrap();
    let file = project
        .files()
        .unwrap()
        .into_iter()
        .find(|file| file.ends_with("pipeline.wzi"))
        .unwrap();
    let reopen = |source: String| {
        Session::open_project_with_sources(&root, &[(file.clone(), source)]).unwrap()
    };
    let source = project.source(&file).unwrap().unwrap().to_string();
    for needle in [
        "let tokens = try lex.tokenize(source)\n",
        "var lines = [\"== {name}\"]\n",
        "lines.push(\"   {text}\")\n",
    ] {
        let at = (source.find(needle).unwrap() + needle.len()) as u32;
        assert_eq!(
            assert_context_agrees(&project, &file, at, reopen),
            FactState::Known
        );
    }
    for (needle, past, cut_ownership) in [
        ("lines = [\"== {name}\"]", 1, FactState::Known),
        (
            "for text in diag.render_all(problems) {",
            1,
            FactState::Unknown,
        ),
    ] {
        let at = source.find(needle).unwrap() + needle.len() + past;
        let offset = at as u32;
        let request = CompilerRequest::new(CompilerProfile::default());
        let answer = project
            .prefix_typability_with_request(&request, &file, offset, 0)
            .unwrap()
            .unwrap();
        request.try_publish().unwrap();
        let cut = reopen(source[..at].to_string());
        assert_eq!(
            assert_context_agrees(&cut, &file, offset, reopen),
            cut_ownership,
            "{needle:?}"
        );
        let witness = answer
            .witness
            .expect("a possible answer carries its witness");
        let witnessed = reopen(format!("{}{witness}", &source[..at]));
        assert!(witnessed.diagnostics().unwrap().is_empty(), "{needle:?}");
        assert_eq!(
            assert_context_agrees(&witnessed, &file, offset, reopen),
            FactState::Known,
            "{needle:?}"
        );
    }
}
