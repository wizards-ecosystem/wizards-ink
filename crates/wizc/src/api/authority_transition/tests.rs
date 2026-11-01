use super::*;

use crate::compiler_control::CompilerProfile;

#[test]
fn owned_candidate_is_discarded_on_cancel_allocation_and_unwind() {
    let before = "pub fn answer() -> Int { 1 }\n";
    let after = "pub fn answer() -> Int { 2 }\n";
    let initial = CompilerRequest::new(CompilerProfile::default());
    let mut session = Session::from_buffer_with_request(&initial, "main.wzi", before).unwrap();
    initial.try_publish().unwrap();
    drop(initial);
    let retained = session.retained();
    for stop in ["cancel", "allocation", "panic"] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let candidate = Candidate(Some(
                session
                    .prepare_edit_with_request(&request, "main.wzi", after)
                    .unwrap()
                    .unwrap(),
            ));
            assert_eq!(
                candidate.0.as_ref().unwrap().view().modules[0].source,
                after
            );
            match stop {
                "cancel" => {
                    request.cancel_handle().cancel();
                }
                "allocation" => {
                    request.fail(CompilerError::AllocationFailed);
                }
                _ => panic!("candidate projection panic"),
            }
            drop(candidate);
        }));
        assert_eq!(result.is_err(), stop == "panic");
        drop(request);
        assert_eq!(session.modules[0].source, before);
        assert_eq!(session.revision("main.wzi").unwrap(), Some(0));
        assert_eq!(session.retained().semantic, retained.semantic);
        assert_eq!(session.retained().arenas.sources, retained.arenas.sources);
        assert_eq!(session.retained().arenas.programs, retained.arenas.programs);
        assert!(
            session
                .effects()
                .unwrap()
                .iter()
                .any(|row| row.function == "answer")
        );
    }
}
