import json
import sys
import tracemalloc


def erase_overlap_intervals(intervals):
    by_end = sorted(intervals, key=lambda interval: interval[1])
    kept_end, removed = by_end[0][1], 0
    for start, end in by_end[1:]:
        if start < kept_end:
            removed += 1
        else:
            kept_end = end
    return removed


def read_pairs(values, cursor):
    assert cursor < len(values)
    count = values[cursor]
    cursor += 1
    assert 0 <= count and 2 * count <= len(values) - cursor
    pairs = [[values[cursor + 2 * k], values[cursor + 2 * k + 1]] for k in range(count)]
    return pairs, cursor + 2 * count


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert parameter == 0
        intervals, cursor = read_pairs(numbers, 0)
        assert cursor == len(numbers)
        if observe:
            erase_overlap_intervals(intervals)
            tracemalloc.start()
            answer = erase_overlap_intervals(intervals)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = erase_overlap_intervals(intervals)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
