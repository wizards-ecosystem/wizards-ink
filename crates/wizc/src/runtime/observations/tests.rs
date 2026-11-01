use super::*;

fn collector(limits: Limits) -> Collector {
    Collector::new(
        &[],
        Backend::Vm,
        47,
        ExecutionProfile::default(),
        Timing::Logical,
        limits,
    )
}

fn event(task: Task, kind: Kind) -> Observation {
    Observation {
        task: Some(task),
        site: None,
        kind,
    }
}

#[test]
fn stale_same_target_wakes_and_reused_slots_cannot_close_a_later_wait() {
    let mut c = collector(Limits::default());
    let task = Task {
        slot: 7,
        generation: 1,
    };
    let wait = Wait::ChannelReceive { id: 3 };
    c.observe(event(task, Kind::Parked { wait, instance: 1 }));
    c.observe(event(task, Kind::WaitAbandoned { wait, instance: 1 }));
    assert!(c.events.last().unwrap().interval.is_some());
    c.observe(event(task, Kind::Parked { wait, instance: 2 }));
    c.observe(event(task, Kind::Woken { wait, instance: 1 }));
    assert!(c.events.last().unwrap().interval.is_none());
    c.observe(event(
        Task {
            generation: 2,
            ..task
        },
        Kind::Woken { wait, instance: 2 },
    ));
    assert!(c.events.last().unwrap().interval.is_none());
    c.observe(event(task, Kind::Woken { wait, instance: 2 }));
    assert_eq!(c.events.last().unwrap().interval.unwrap().steps, 3);
    c.observe(event(task, Kind::Woken { wait, instance: 2 }));
    assert!(c.events.last().unwrap().interval.is_none());
    let row = c
        .aggregates
        .iter()
        .find(|row| {
            row.task == Some(task)
                && row.kind
                    == Category::Parked {
                        cause: WaitCause::ChannelReceive,
                    }
        })
        .unwrap();
    assert_eq!(row.count, 2);
}

#[test]
fn queue_withdrawal_and_retirement_do_not_leave_pairable_intervals() {
    let mut c = collector(Limits::default());
    let task = Task {
        slot: 2,
        generation: 4,
    };
    for kind in [
        Kind::Queued,
        Kind::QueueAbandoned,
        Kind::Resumed,
        Kind::Queued,
        Kind::Retired,
        Kind::Resumed,
    ] {
        c.observe(event(task, kind));
    }
    assert!(c.events[1].interval.is_some());
    assert!(c.events[2].interval.is_none());
    assert!(c.events[5].interval.is_none());
}

#[test]
fn every_capacity_refusal_keeps_trace_and_profile_counts_consistent() {
    for (limits, reason) in [
        (
            Limits {
                events: 1,
                ..Limits::default()
            },
            Refusal::EventCapacity,
        ),
        (
            Limits {
                tasks: 1,
                ..Limits::default()
            },
            Refusal::TaskCapacity,
        ),
        (
            Limits {
                aggregates: 1,
                ..Limits::default()
            },
            Refusal::AggregateCapacity,
        ),
    ] {
        let mut c = collector(limits);
        c.observe(event(
            Task {
                slot: 1,
                generation: 1,
            },
            Kind::Queued,
        ));
        c.observe(event(
            Task {
                slot: 2,
                generation: 1,
            },
            Kind::Resumed,
        ));
        c.observe(event(
            Task {
                slot: 1,
                generation: 1,
            },
            Kind::Retired,
        ));
        assert_eq!(c.refusal, Some(reason));
        assert_eq!(c.observed, 3);
        assert_eq!(c.omitted, 2);
        assert_eq!(c.events.len(), 1);
        assert_eq!(c.aggregates.iter().map(|row| row.count).sum::<u64>(), 1);
        assert!(c.events.capacity() <= limits.events);
        assert!(c.tasks.capacity() <= limits.tasks);
        assert!(c.aggregates.capacity() <= limits.aggregates);
    }
    let mut c = collector(Limits::default());
    c.observe(Observation {
        task: None,
        site: None,
        kind: Kind::Refused {
            reason: Refusal::IdentityExhausted,
        },
    });
    assert_eq!(c.refusal, Some(Refusal::IdentityExhausted));
    assert_eq!(c.omitted, 1);
    assert!(c.events.is_empty() && c.aggregates.is_empty());
}

#[test]
fn trace_and_profile_name_the_same_reason_for_an_absent_source() {
    let mut c = collector(Limits::default());
    let task = Task {
        slot: 1,
        generation: 0,
    };
    c.observe(event(
        task,
        Kind::HostBegin {
            operation: HostOperation::Stdout,
        },
    ));
    c.observe(event(task, Kind::Retired));
    c.observe(Observation {
        task: Some(task),
        site: Some(SourceSite {
            module: 99,
            span: Span::new(0, 1),
            body: None,
            pc: None,
        }),
        kind: Kind::Queued,
    });
    let reasons: Vec<_> = c.events.iter().map(|event| event.absent_source).collect();
    assert_eq!(
        reasons,
        [
            Some(AbsentSource::HostEntry),
            Some(AbsentSource::RuntimeTransition),
            Some(AbsentSource::MetadataRefused),
        ]
    );
    let summary = String::from_utf8(c.summary().unwrap()).unwrap();
    for location in [
        "\n<host entry> task",
        "\n<runtime transition> task",
        "\n<source metadata refused> task",
    ] {
        assert!(summary.contains(location), "{summary}");
    }
    assert!(!summary.contains("<source unavailable>"));
}

#[test]
fn report_output_capacity_is_fallible_and_never_exceeds_its_budget() {
    let mut output = BoundedOutput::new(3);
    output.write_all(b"abc").unwrap();
    assert!(output.write_all(b"d").is_err());
    assert_eq!(output.bytes, b"abc");
    assert!(output.bytes.capacity() <= 3);
    let c = collector(Limits {
        output_bytes: 1,
        ..Limits::default()
    });
    assert!(c.json().is_err());
    assert!(c.summary().is_err());
}
