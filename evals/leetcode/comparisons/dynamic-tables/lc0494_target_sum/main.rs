#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn find_target_sum_ways(nums: &[i64], target: i64) -> i64 {
    let total: i64 = nums.iter().sum();
    if target.abs() > total {
        return 0;
    }
    let mut ways = vec![0i64; 2 * total as usize + 1];
    ways[total as usize] = 1;
    for &num in nums {
        let mut next = vec![0i64; ways.len()];
        for (at, &count) in ways.iter().enumerate() {
            if count != 0 {
                next[at + num as usize] += count;
                next[at - num as usize] += count;
            }
        }
        ways = next;
    }
    ways[(total + target) as usize]
}

fn read_vector<'a>(values: &'a [i64], cursor: &mut usize) -> &'a [i64] {
    let size = usize::try_from(*values.get(*cursor).expect("vector count"))
        .expect("nonnegative vector count");
    *cursor += 1;
    assert!(size <= values.len() - *cursor);
    let start = *cursor;
    *cursor += size;
    &values[start..*cursor]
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
        let (target, numbers) = (parsed[0], &parsed[1..]);
        let mut cursor = 0;
        let nums = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(find_target_sum_ways(nums, target));
                let (answer, counts) = allocation_observer::measure(|| find_target_sum_ways(nums, target));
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
            find_target_sum_ways(nums, target)
        };
        let _ = index;
        println!("R {answer}");
    }
}
