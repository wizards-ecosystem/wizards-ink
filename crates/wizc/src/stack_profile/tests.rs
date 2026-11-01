use std::sync::Arc;

use super::{ACTIVE, measure, sample};

#[test]
fn nested_measurements_and_unwind_restore_the_parent() {
    sample("outside");
    let ((), outer) = measure("outer", || {
        sample("outer.before");
        let ((), inner) = measure("inner", || sample("inner"));
        assert!(inner.sites.contains_key("inner"));
        assert!(!inner.sites.contains_key("outer.before"));
        assert!(
            std::panic::catch_unwind(|| {
                measure("unwinding", || panic!("measurement unwinds"));
            })
            .is_err()
        );
        sample("outer.after");
    });
    assert!(outer.sites.contains_key("outer.before"));
    assert!(outer.sites.contains_key("outer.after"));
    assert!(!outer.sites.contains_key("inner"));
    assert!(!outer.sites.contains_key("outside"));
    ACTIVE.with_borrow(|active| assert!(active.is_empty()));
    for name in ["calibration.baseline", "calibration.nested"] {
        assert_eq!(outer.sites[name].samples, 1);
    }
}

#[test]
fn overlapping_threads_have_independent_records() {
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let threads: Vec<_> = ["first", "second"]
        .into_iter()
        .map(|name| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                measure(name, || {
                    barrier.wait();
                    sample(name);
                    sample(name);
                })
                .1
            })
        })
        .collect();
    for thread in threads {
        let report = thread.join().expect("ordinary thread");
        assert_eq!(report.sites[report.label.as_str()].samples, 2);
        assert_eq!(report.sites.len(), 3);
    }
}
