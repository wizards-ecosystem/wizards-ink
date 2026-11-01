use super::{Cause, Event, Kind};

const ENTRY: &str = include_str!("../fixtures/embedded/programs/guest_depth_tree/entry-01.wzi");
const CHAIN: &str = include_str!("../fixtures/embedded/programs/guest_depth_tree/chain-01.wzi");
const VALUES: &str = include_str!("../fixtures/embedded/programs/guest_depth_tree/values-01.wzi");
const SEQUENTIAL: &str =
    include_str!("../fixtures/embedded/programs/guest_depth_tree/sequential-01.wzi");
const TRANSFER: &str =
    include_str!("../fixtures/embedded/programs/guest_depth_tree/transferred-01.wzi");
const CLEANUP: &str = include_str!("../fixtures/embedded/programs/guest_depth_tree/cleanup-01.wzi");
const TASKS: &str = include_str!(
    "../fixtures/embedded/programs/guest_depth_vm/children_inherit_the_limit_and_do_not_inherit_occupied_depth_or_ancestry-01.wzi"
);
const CHILD_FAILURE: &str = include_str!(
    "../fixtures/embedded/programs/guest_depth_vm/a_child_limit_cancels_and_closes_its_waiting_sibling_before_root_cleanup-01.wzi"
);
const CHILD_CLEANUP_FAILURE: &str = include_str!(
    "../fixtures/embedded/programs/guest_depth_vm/child_depth_failure_keeps_waiting_cleanup_failure_and_replays_after_quiescence-01.wzi"
);
const TERMINATION: &str =
    include_str!("../fixtures/embedded/programs/guest_depth_tree/termination-cleanup-01.wzi");
const NESTED_TERMINATION: &str = include_str!(
    "../fixtures/embedded/programs/guest_depth_tree/nested-termination-cleanup-01.wzi"
);
const EXPLICIT: &str =
    include_str!("../fixtures/embedded/programs/guest_depth_oracle/explicit-01.wzi");
const ARITHMETIC_LOOP: &str =
    include_str!("../fixtures/embedded/programs/guest_depth_artifact/loop-01.wzi");
const DEFAULTS: &str =
    include_str!("../fixtures/embedded/programs/guest_depth_oracle/defaults-01.wzi");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Adapter {
    Synchronous,
    Tasks,
    Native,
    Repl,
    DefaultProfile,
    ModelOnly,
}

pub(crate) struct Variant {
    pub label: &'static str,
    pub maximum: u32,
    pub events: Vec<Event>,
    pub source: &'static str,
    pub adapter: Adapter,
    pub arguments: u8,
}

pub(crate) struct Scenario {
    pub id: &'static str,
    pub variants: Vec<Variant>,
}

fn enter(task: usize, name: &'static str) -> Event {
    Event::Enter {
        task,
        name,
        kind: Kind::Guest,
        arguments: Vec::new(),
    }
}

fn own(task: usize, name: &'static str, helper: bool) -> Event {
    Event::Own { task, name, helper }
}

fn effect(task: usize, text: &'static str) -> Event {
    Event::Effect { task, text }
}

fn variant(
    label: &'static str,
    maximum: u32,
    source: &'static str,
    adapter: Adapter,
    mut events: Vec<Event>,
) -> Variant {
    events.push(Event::Finish);
    Variant {
        label,
        maximum,
        source,
        adapter,
        events,
        arguments: 0,
    }
}

fn chain() -> Vec<Event> {
    vec![
        enter(0, "main"),
        enter(0, "first"),
        enter(0, "second"),
        enter(0, "leaf"),
        Event::End(0),
        Event::End(0),
        Event::End(0),
        effect(0, "7\n"),
        Event::End(0),
    ]
}

pub(crate) fn scenarios() -> Vec<Scenario> {
    let mut rows = Vec::new();
    rows.push(Scenario {
        id: "entry_zero_and_one",
        variants: [0, 1]
            .into_iter()
            .map(|maximum| {
                variant(
                    if maximum == 0 { "zero" } else { "one" },
                    maximum,
                    ENTRY,
                    Adapter::Synchronous,
                    vec![enter(0, "main"), effect(0, "body\n"), Event::End(0)],
                )
            })
            .collect(),
    });
    rows.push(Scenario {
        id: "four_frame_named_chain",
        variants: [3, 4]
            .into_iter()
            .map(|maximum| {
                variant(
                    if maximum == 3 { "refused" } else { "admitted" },
                    maximum,
                    CHAIN,
                    Adapter::Synchronous,
                    chain(),
                )
            })
            .collect(),
    });
    rows.push(Scenario {
        id: "closures_and_function_values",
        variants: [2, 3]
            .into_iter()
            .map(|maximum| {
                variant(
                    if maximum == 2 { "refused" } else { "admitted" },
                    maximum,
                    VALUES,
                    Adapter::Synchronous,
                    vec![
                        enter(0, "main"),
                        enter(0, "increment"),
                        Event::End(0),
                        enter(0, "fn(..)"),
                        enter(0, "increment"),
                        Event::End(0),
                        Event::End(0),
                        effect(0, "2 3\n"),
                        Event::End(0),
                    ],
                )
            })
            .collect(),
    });
    let mut sequential = vec![enter(0, "main")];
    for _ in 0..20 {
        sequential.extend([enter(0, "leaf"), Event::End(0)]);
    }
    sequential.extend([effect(0, "100\n"), Event::End(0)]);
    rows.push(Scenario {
        id: "loops_and_sequential_calls",
        variants: vec![
            variant(
                "arithmetic-loop",
                1,
                ARITHMETIC_LOOP,
                Adapter::Synchronous,
                vec![enter(0, "main"), effect(0, "100\n"), Event::End(0)],
            ),
            variant(
                "twenty-sequential",
                2,
                SEQUENTIAL,
                Adapter::Synchronous,
                sequential,
            ),
        ],
    });
    rows.push(Scenario {
        id: "constant_defaults_are_synthetic",
        variants: [1, 2]
            .into_iter()
            .map(|maximum| {
                variant(
                    if maximum == 1 {
                        "refused-function"
                    } else {
                        "explicit-and-default"
                    },
                    maximum,
                    DEFAULTS,
                    Adapter::Synchronous,
                    vec![
                        enter(0, "main"),
                        Event::Enter {
                            task: 0,
                            name: "constant",
                            kind: Kind::Synthetic,
                            arguments: Vec::new(),
                        },
                        Event::End(0),
                        Event::Enter {
                            task: 0,
                            name: "default",
                            kind: Kind::Synthetic,
                            arguments: Vec::new(),
                        },
                        Event::End(0),
                        enter(0, "leaf"),
                        Event::End(0),
                        enter(0, "leaf"),
                        Event::End(0),
                        effect(0, "10\n"),
                        Event::End(0),
                    ],
                )
            })
            .collect(),
    });
    rows.push(Scenario {
        id: "refused_transferred_resource_and_inout",
        variants: vec![variant(
            "refused-transfer",
            1,
            TRANSFER,
            Adapter::Synchronous,
            vec![
                enter(0, "main"),
                own(0, "outer", false),
                own(0, "borrowed", false),
                own(0, "value", false),
                Event::Enter {
                    task: 0,
                    name: "take",
                    kind: Kind::Guest,
                    arguments: vec!["value", "borrowed"],
                },
                effect(0, "entered\n"),
                Event::End(0),
                effect(0, "after\n"),
                Event::End(0),
            ],
        )],
    });
    rows.push(Scenario {
        id: "cleanup_entry_at_saturation",
        variants: vec![variant(
            "implicit-saturated",
            1,
            CLEANUP,
            Adapter::Synchronous,
            vec![enter(0, "main"), own(0, "implicit", true), Event::End(0)],
        )],
    });
    rows.push(Scenario {
        id: "cleanup_with_one_remaining_guest_slot",
        variants: vec![
            variant(
                "implicit",
                2,
                CLEANUP,
                Adapter::Synchronous,
                vec![enter(0, "main"), own(0, "implicit", true), Event::End(0)],
            ),
            variant(
                "explicit",
                2,
                EXPLICIT,
                Adapter::Synchronous,
                vec![
                    enter(0, "main"),
                    own(0, "explicit", true),
                    Event::Enter {
                        task: 0,
                        name: "close",
                        kind: Kind::Guest,
                        arguments: vec!["explicit"],
                    },
                    Event::Consume {
                        task: 0,
                        name: "explicit",
                    },
                    effect(0, "closed explicit\n"),
                    enter(0, "helper"),
                    effect(0, "helper\n"),
                    Event::End(0),
                    Event::End(0),
                    Event::End(0),
                ],
            ),
        ],
    });
    let mut tasks = vec![enter(0, "main")];
    for first in [1, 4] {
        tasks.push(enter(0, "relay"));
        for child in first..first + 3 {
            let parent = if child == first { 0 } else { child - 1 };
            tasks.extend([
                Event::Spawn { parent, child },
                enter(child, "relay"),
                Event::Park(parent),
            ]);
        }
        for child in (first..first + 3).rev() {
            let parent = if child == first { 0 } else { child - 1 };
            tasks.extend([
                Event::End(child),
                Event::End(child),
                Event::Resume(parent),
                Event::Join { parent, child },
            ]);
        }
        tasks.push(Event::End(0));
    }
    tasks.extend([effect(0, "14\n"), Event::End(0)]);
    rows.push(Scenario {
        id: "task_roots_and_parent_ancestry",
        variants: vec![variant("nested-repeated", 2, TASKS, Adapter::Tasks, tasks)],
    });
    rows.push(Scenario {
        id: "first_child_limit_and_shielded_cleanup",
        variants: vec![
            variant(
                "child-first",
                1,
                CHILD_FAILURE,
                Adapter::Tasks,
                vec![
                    enter(0, "main"),
                    own(0, "root", false),
                    Event::Spawn {
                        parent: 0,
                        child: 1,
                    },
                    own(1, "waiting", false),
                    Event::Park(1),
                    Event::Spawn {
                        parent: 0,
                        child: 2,
                    },
                    own(2, "failing", false),
                    enter(2, "leaf"),
                    Event::End(2),
                    Event::End(2),
                    Event::Resume(1),
                    Event::End(1),
                    Event::End(0),
                ],
            ),
            variant(
                "later-sibling-cleanup-failure",
                2,
                CHILD_CLEANUP_FAILURE,
                Adapter::Tasks,
                vec![
                    enter(0, "main"),
                    own(0, "root", false),
                    Event::Spawn {
                        parent: 0,
                        child: 1,
                    },
                    own(1, "waiting", false),
                    Event::Park(1),
                    Event::Spawn {
                        parent: 0,
                        child: 2,
                    },
                    own(2, "failing", false),
                    enter(2, "trigger"),
                    enter(2, "leaf"),
                    Event::End(2),
                    Event::End(2),
                    Event::End(2),
                    Event::Resume(1),
                    effect(1, "waiting resumed\n"),
                    Event::CleanupOwned {
                        task: 1,
                        name: "waiting",
                    },
                    enter(1, "helper"),
                    enter(1, "cleanup_leaf"),
                    Event::End(1),
                    Event::End(1),
                    Event::End(1),
                    Event::End(1),
                    effect(0, "scope resumed\n"),
                    Event::End(0),
                ],
            ),
        ],
    });
    let mut native = Vec::new();
    for maximum in [3, 4] {
        let mut events = chain();
        events.splice(
            4..4,
            [
                Event::Park(0),
                Event::Resume(0),
                Event::Delivery { task: 0 },
            ],
        );
        native.push(variant(
            if maximum == 3 {
                "summary-refused"
            } else {
                "summary-resumed"
            },
            maximum,
            CHAIN,
            Adapter::Native,
            events,
        ));
    }
    native.push(variant(
        "retained-delivery",
        2,
        "",
        Adapter::ModelOnly,
        vec![
            enter(0, "main"),
            own(0, "argument", true),
            Event::Enter {
                task: 0,
                name: "transfer",
                kind: Kind::Guest,
                arguments: vec!["argument"],
            },
            Event::FailedDelivery {
                task: 0,
                retire_early: false,
            },
            Event::End(0),
        ],
    ));
    rows.push(Scenario {
        id: "native_handoff_and_summaries",
        variants: native,
    });
    rows.push(Scenario {
        id: "repl_and_fresh_execution",
        variants: [1, 2]
            .into_iter()
            .map(|maximum| {
                variant(
                    if maximum == 1 { "rollback" } else { "success" },
                    maximum,
                    "",
                    Adapter::Repl,
                    vec![
                        enter(0, "main"),
                        Event::End(0),
                        Event::Finish,
                        enter(0, "main"),
                        enter(0, "leaf"),
                        Event::End(0),
                        effect(0, "9\n"),
                        Event::End(0),
                        Event::Finish,
                        enter(0, "main"),
                        effect(0, "1\n"),
                        Event::End(0),
                    ],
                )
            })
            .collect(),
    });
    let mut signals = Vec::new();
    for requested in [0, 4] {
        for maximum in [1, 2] {
            let mut v = variant(
                match (requested, maximum) {
                    (0, 1) => "zero-refused-cleanup",
                    (0, 2) => "zero-cleanup",
                    (4, 1) => "four-refused-cleanup",
                    _ => "four-cleanup",
                },
                maximum,
                TERMINATION,
                Adapter::Synchronous,
                vec![
                    enter(0, "main"),
                    own(0, "first", true),
                    own(0, "second", true),
                    Event::Signal {
                        task: 0,
                        cause: Cause::Termination(requested),
                    },
                    Event::End(0),
                ],
            );
            v.arguments = requested;
            signals.push(v);
        }
    }
    for requested in [0, 7] {
        for maximum in [1, 2] {
            let mut v = variant(
                match (requested, maximum) {
                    (0, 1) => "nested-zero-refused",
                    (0, 2) => "nested-zero-cleanup",
                    (7, 1) => "nested-seven-refused",
                    _ => "nested-seven-cleanup",
                },
                maximum,
                NESTED_TERMINATION,
                Adapter::Synchronous,
                vec![
                    enter(0, "main"),
                    own(0, "remaining", false),
                    own(0, "outer", false),
                    Event::Signal {
                        task: 0,
                        cause: Cause::Termination(requested),
                    },
                    Event::CleanupOwned {
                        task: 0,
                        name: "outer",
                    },
                    own(0, "inner", true),
                    Event::Signal {
                        task: 0,
                        cause: Cause::Termination(4),
                    },
                    Event::End(0),
                    Event::End(0),
                ],
            );
            v.arguments = requested;
            signals.push(v);
        }
    }
    rows.push(Scenario {
        id: "primary_cause_precedence",
        variants: signals,
    });
    rows.push(Scenario {
        id: "profile_and_abstract_minimum",
        variants: vec![variant(
            "default-and-explicit",
            65_536,
            ENTRY,
            Adapter::DefaultProfile,
            vec![enter(0, "main"), effect(0, "body\n"), Event::End(0)],
        )],
    });
    rows
}
