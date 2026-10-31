use super::*;

#[test]
fn polling_keeps_poisoned_state_visible_before_and_after_a_stop() {
    for stopped in [false, true] {
        let control = CompilerControl::new(CompilerProfile::default());
        if stopped {
            assert!(control.stop(CompilerError::Cancelled));
        }
        let poisoning = control.clone();
        assert!(
            std::thread::spawn(move || {
                let _state = poisoning.operation.state.lock().unwrap();
                panic!("poison the compiler state");
            })
            .join()
            .is_err()
        );
        assert!(std::panic::catch_unwind(|| control.poll()).is_err());
        assert!(std::panic::catch_unwind(|| control.charge_work(0)).is_err());
        assert!(std::panic::catch_unwind(|| control.charge_storage(0)).is_err());
    }
}
