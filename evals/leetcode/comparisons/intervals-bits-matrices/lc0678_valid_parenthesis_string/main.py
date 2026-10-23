import json
import sys
import tracemalloc


def check_valid_string(s):
    low = high = 0
    for c in s:
        low = low + 1 if c == "(" else max(low - 1, 0)
        high = high - 1 if c == ")" else high + 1
        if high < 0:
            return False
    return low == 0


def read_string(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return "".join(map(chr, values[cursor:cursor + size])), cursor + size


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
        s, cursor = read_string(numbers, 0)
        assert cursor == len(numbers)
        if observe:
            check_valid_string(s)
            tracemalloc.start()
            answer = check_valid_string(s)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = check_valid_string(s)
        print(f"R {int(answer)}")


if __name__ == "__main__":
    main()
