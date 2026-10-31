use crate::api::Session;
use crate::compiler_control::{CompilerProfile, CompilerRequest};

#[test]
fn source_header_is_independent_of_channel_body_exercise() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(
        &request,
        "main.wzi",
        "pub fn answer(ch: Channel<Int>) -> Int? { None }\n",
    )
    .unwrap();
    request.try_publish().unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    let before = session
        .checked
        .authority_headers(request.control(), &session.modules)
        .unwrap();
    let after = Session::from_buffer_with_request(
        &request,
        "main.wzi",
        "pub fn answer(ch: Channel<Int>) -> Int? { ch.receive() }\n",
    )
    .unwrap();
    let headers = after
        .checked
        .authority_headers(request.control(), &after.modules)
        .unwrap();
    for (old, new) in before.records.iter().zip(&headers.records) {
        assert!(
            old.key.same(request.control(), &new.key).unwrap(),
            "key {}:{}",
            old.key.module,
            old.key.name
        );
        assert!(
            old.outline.same(request.control(), &new.outline).unwrap(),
            "{}:{}\nbefore: {}\nafter: {}",
            old.key.module,
            old.key.name,
            old.outline.describe(),
            new.outline.describe()
        );
    }

    headers.retire(request.control()).unwrap();
    before.retire(request.control()).unwrap();
}
