use wasmparser::{CanonicalFunction, CanonicalOption, Parser, Payload};

use super::world::Refusal;

/// The asynchronous canonical ABI is refused from the artifact's own text, before any engine sees it.
pub(super) fn refuse_async(bytes: &[u8]) -> Result<(), Refusal> {
    for payload in Parser::new(0).parse_all(bytes) {
        let Ok(Payload::ComponentCanonicalSection(reader)) = payload else {
            continue;
        };
        for function in reader {
            let Ok(function) = function else {
                continue;
            };
            let async_options = |options: &[CanonicalOption]| {
                options.iter().any(|option| {
                    matches!(
                        option,
                        CanonicalOption::Async | CanonicalOption::Callback(_)
                    )
                })
            };
            let asynchronous = match &function {
                CanonicalFunction::Lift { options, .. }
                | CanonicalFunction::Lower { options, .. } => async_options(options),
                CanonicalFunction::ResourceNew { .. }
                | CanonicalFunction::ResourceDrop { .. }
                | CanonicalFunction::ResourceRep { .. } => false,
                _ => true,
            };
            if asynchronous {
                return Err(Refusal::Unsupported(
                    crate::foreign::contract::Reason::AsyncCanonicalAbi,
                    "it uses the asynchronous canonical ABI".to_string(),
                ));
            }
        }
    }
    Ok(())
}
