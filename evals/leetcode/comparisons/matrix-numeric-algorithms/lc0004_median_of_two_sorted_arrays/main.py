# WZAUDIT: original numeric/matrix solver with strict integer transport.

import json
import sys
import tracemalloc


def find_median_sorted_arrays(first, second):
    if len(first) > len(second):
        first, second = second, first
    low, high = 0, len(first)
    half = (len(first) + len(second) + 1) // 2
    while low <= high:
        a = (low + high) // 2
        b = half - a
        left_a = first[a - 1] if a else float("-inf")
        left_b = second[b - 1] if b else float("-inf")
        right_a = first[a] if a < len(first) else float("inf")
        right_b = second[b] if b < len(second) else float("inf")
        if left_a <= right_b and left_b <= right_a:
            left = max(left_a, left_b)
            return float(left) if (len(first) + len(second)) % 2 else (left + min(right_a, right_b)) / 2.0
        if left_a > right_b:
            high = a - 1
        else:
            low = a + 1
    raise ValueError("unordered median input")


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
        assert numbers and 0 <= numbers[0] <= len(numbers) - 1
        count = numbers[0]
        values = numbers[1:1 + count]
        cursor = 1 + count
        assert cursor < len(numbers) and numbers[cursor] >= 0 and numbers[cursor] == len(numbers) - cursor - 1
        second = numbers[cursor + 1:]
        assert parameter == 0
        if observe:
            find_median_sorted_arrays(values, second)
            tracemalloc.start()
            answer = find_median_sorted_arrays(values, second)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = find_median_sorted_arrays(values, second)
        flat = [int(answer * 2.0)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
