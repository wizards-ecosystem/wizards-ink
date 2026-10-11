# WZAUDIT: original numeric/matrix solver with strict integer transport.

import json
import sys
import tracemalloc


def merge_intervals(intervals):
    ordered = sorted(intervals)
    left, right = ordered[0]
    answer = []
    for start, end in ordered:
        if start <= right:
            right = max(right, end)
        else:
            answer.append((left, right))
            left, right = start, end
    answer.append((left, right))
    return answer


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert all(str(value) == token for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert len(numbers) >= 1
        count = numbers[0]
        assert count >= 0 and 2 * count == len(numbers) - 1
        pairs = list(zip(numbers[1:1 + count], numbers[1 + count:]))
        assert parameter == 0
        if observe:
            merge_intervals(pairs)
            tracemalloc.start()
            answer = merge_intervals(pairs)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = merge_intervals(pairs)
        flat = [len(answer), *[v for pair in answer for v in pair]]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
