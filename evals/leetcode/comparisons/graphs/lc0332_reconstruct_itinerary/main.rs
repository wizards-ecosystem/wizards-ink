#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

use std::collections::HashMap;

fn find_itinerary(tickets: &[Vec<String>]) -> Vec<String> {
    let mut ordered = tickets.to_vec();
    ordered.sort_unstable_by(|a, b| b.cmp(a));
    let mut departures: HashMap<&str, Vec<&str>> = HashMap::new();
    for ticket in &ordered {
        departures.entry(&ticket[0]).or_default().push(&ticket[1]);
    }
    let (mut route, mut stack) = (Vec::new(), vec!["JFK"]);
    while let Some(&airport) = stack.last() {
        match departures.get_mut(airport).and_then(Vec::pop) {
            Some(next) => stack.push(next),
            None => route.push(stack.pop().expect("airport").to_string()),
        }
    }
    route.reverse();
    route
}

fn read_tickets(numbers: &[i64]) -> Vec<Vec<String>> {
    let count = usize::try_from(*numbers.first().expect("ticket count")).expect("ticket count");
    assert!(
        count <= numbers.len() && numbers.len() == 1 + 6 * count,
        "ticket framing"
    );
    let letters: Vec<char> = numbers[1..]
        .iter()
        .map(|&point| char::from_u32(point as u32).expect("code point"))
        .collect();
    letters
        .chunks_exact(6)
        .map(|ticket| vec![ticket[..3].iter().collect(), ticket[3..].iter().collect()])
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert!(
        args.len() == 2 || args.len() == 3 && args[2] == "--observe",
        "usage: driver CASES [--observe]"
    );
    let observe = args.len() == 3;
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for (index, line) in text.lines().enumerate() {
        let parsed: Vec<i64> = line
            .split(' ')
            .map(|token| {
                let value = token.parse::<i64>().expect("integer input");
                assert_eq!(value.to_string(), token, "noncanonical integer");
                value
            })
            .collect();
        assert_eq!(parsed[0], 0, "unused parameter must be zero");
        let tickets = read_tickets(&parsed[1..]);
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(find_itinerary(&tickets));
                let (answer, counts) = allocation_observer::measure(|| find_itinerary(&tickets));
                eprintln!(
                    "{{\"case\":{},\"allocations\":{},\"deallocations\":{},\"reallocations\":{},\"requested_bytes\":{},\"freed_bytes\":{},\"boundary\":\"solver after input construction; one unmeasured warmup; allocator events, not live bytes\"}}",
                    index,
                    counts.allocations,
                    counts.deallocations,
                    counts.reallocations,
                    counts.requested_bytes,
                    counts.freed_bytes
                );
                answer
            }
            #[cfg(not(allocation_observer))]
            {
                panic!("observer not built; compile separate instrumented driver");
            }
        } else {
            find_itinerary(&tickets)
        };
        let _ = index;
        let mut parts = vec!["R".to_string(), answer.len().to_string()];
        parts.extend(
            answer
                .iter()
                .flat_map(|name| name.chars())
                .map(|letter| u32::from(letter).to_string()),
        );
        println!("{}", parts.join(" "));
    }
}
