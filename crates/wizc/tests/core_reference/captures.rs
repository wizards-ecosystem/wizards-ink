#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Case {
    Snapshot { initial: i64, later: i64 },
    Shared(Vec<i64>),
    ArgumentSnapshot(i64),
}

#[derive(Clone, Copy)]
enum Capture {
    Snapshot(i64),
    Cell(usize),
}

#[derive(Default)]
struct Store(Vec<i64>);

impl Store {
    fn cell(&mut self, value: i64) -> usize {
        let id = self.0.len();
        self.0.push(value);
        id
    }

    fn read(&self, capture: Capture) -> i64 {
        match capture {
            Capture::Snapshot(value) => value,
            Capture::Cell(id) => self.0[id],
        }
    }

    fn add(&mut self, capture: Capture, delta: i64) {
        let Capture::Cell(id) = capture else {
            panic!("an escaping snapshot cannot write its original cell");
        };
        self.0[id] += delta;
    }
}

pub(crate) fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for initial in -2..=2 {
        for later in -2..=2 {
            cases.push(Case::Snapshot { initial, later });
        }
    }
    for first in -1..=1 {
        for second in -1..=1 {
            for third in -1..=1 {
                cases.push(Case::Shared(vec![first, second, third]));
            }
        }
    }
    for initial in -2..=2 {
        cases.push(Case::ArgumentSnapshot(initial));
    }
    cases
}

pub(crate) fn evaluate(case: &Case) -> String {
    let mut store = Store::default();
    match case {
        Case::Snapshot { initial, later } => {
            let id = store.cell(*initial);
            let capture = Capture::Snapshot(store.0[id]);
            store.0[id] = *later;
            format!("{}\n", store.read(capture))
        }
        Case::Shared(values) => {
            let capture = Capture::Cell(store.cell(0));
            let mut mapped = Vec::new();
            for &value in values {
                store.add(capture, value);
                mapped.push(value * 2);
            }
            format!("{mapped:?} {}\n", store.read(capture))
        }
        Case::ArgumentSnapshot(initial) => {
            let mut caller = [Some(*initial)];
            let argument = caller
                .iter()
                .map(|value| value.unwrap())
                .collect::<Vec<_>>();
            let mut taken = caller[0].take().expect("an admitted inout place");
            taken += 1;
            caller[0] = Some(taken);
            let first_result = argument[0];
            format!("{first_result}\n{}\n", caller[0].unwrap())
        }
    }
}

#[test]
fn snapshots_shared_cells_and_delivery_have_independent_controls() {
    assert_eq!(cases().len(), 57);
    assert_eq!(
        evaluate(&Case::Snapshot {
            initial: 2,
            later: -2
        }),
        "2\n"
    );
    assert_eq!(evaluate(&Case::Shared(vec![-1, 1, 0])), "[-2, 2, 0] 0\n");
    assert_eq!(evaluate(&Case::ArgumentSnapshot(-2)), "-2\n-1\n");
}
