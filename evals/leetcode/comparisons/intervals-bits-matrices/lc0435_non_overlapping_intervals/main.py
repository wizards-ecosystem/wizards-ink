import sys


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
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert parameter == 0
        intervals, cursor = read_pairs(numbers, 0)
        assert cursor == len(numbers)
        answer = erase_overlap_intervals(intervals)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
