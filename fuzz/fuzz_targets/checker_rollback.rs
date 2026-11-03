use wizc::api::Session;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};
use wizc::project;

const INITIAL: &str = include_str!("../fixtures/session_initial.wzi");

#[derive(PartialEq, Debug)]
struct Published {
    source: String,
    revision: u64,
    diagnostics: wizards_ink_fuzz::Diagnostics,
}

fn main() {
    let data = wizards_ink_fuzz::input();
    let source = wizards_ink_fuzz::source(&data, 2, 16 * 1024);
    let mut session = open(INITIAL);
    let before = published(&session);
    roll_back_requested_edit(&mut session, &data, &source);
    assert_eq!(published(&session), before);

    let candidate_answer = discarded_candidate_answer(&mut session, &source);
    assert_eq!(published(&session), before);
    let fresh = published(&open(&source));
    assert_eq!(candidate_answer, fresh.diagnostics);

    session
        .prepare_edit("main.wzi", &source)
        .expect("bounded candidate prepares within profile v1")
        .expect("main.wzi remains present")
        .commit();
    let committed = published(&session);
    assert_eq!(committed.source, fresh.source);
    let expected_revision = if fresh.source == before.source {
        before.revision
    } else {
        before.revision + 1
    };
    assert_eq!(committed.revision, expected_revision);
    assert_eq!(committed.diagnostics, fresh.diagnostics);
}

fn open(source: &str) -> Session {
    Session::from_modules(
        vec![
            project::analyze_source("main", "main.wzi", source.to_owned())
                .expect("bounded source analyzes within profile v1"),
        ],
        0,
    )
    .expect("bounded source opens a session within profile v1")
}

fn published(session: &Session) -> Published {
    Published {
        source: session
            .view()
            .source("main.wzi")
            .expect("published source query succeeds")
            .expect("main.wzi source remains published")
            .to_owned(),
        revision: session
            .revision("main.wzi")
            .expect("published revision query succeeds")
            .expect("main.wzi revision remains published"),
        diagnostics: wizards_ink_fuzz::diagnostics(session.view()),
    }
}

fn roll_back_requested_edit(session: &mut Session, data: &[u8], source: &str) {
    let work = u64::from(data.first().copied().unwrap_or_default())
        | (u64::from(data.get(1).copied().unwrap_or_default()) << 8);
    let profile = CompilerLimits {
        work,
        ..CompilerLimits::V1
    }
    .validate()
    .expect("work is within profile v1");
    let request = CompilerRequest::new(profile);
    let cancelled = data.first().is_some_and(|byte| byte & 1 != 0);
    if cancelled {
        assert!(request.cancel_handle().cancel());
    }
    match session.prepare_edit_with_request(&request, "main.wzi", source) {
        Ok(Some(candidate)) => {
            assert!(!cancelled);
            assert_ne!(work, 0);
            let _ = wizards_ink_fuzz::diagnostics(candidate.view());
            drop(candidate);
            request
                .try_publish()
                .expect("rolled-back candidate request publishes");
        }
        Ok(None) => panic!("main.wzi remains present"),
        Err(error) => {
            if cancelled {
                assert_eq!(error, CompilerError::Cancelled);
            } else {
                assert!(matches!(
                    error,
                    CompilerError::BudgetExceeded { .. }
                        | CompilerError::MeterOverflow { .. }
                        | CompilerError::AllocationFailed
                ));
            }
            assert_eq!(request.poll(), Err(error.clone()));
            assert_eq!(request.try_publish(), Err(error));
        }
    }
}

fn discarded_candidate_answer(
    session: &mut Session,
    source: &str,
) -> wizards_ink_fuzz::Diagnostics {
    let candidate = session
        .prepare_edit("main.wzi", source)
        .expect("bounded candidate prepares within profile v1")
        .expect("main.wzi remains present");
    wizards_ink_fuzz::diagnostics(candidate.view())
}
