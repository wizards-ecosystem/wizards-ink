import json
import sys
import tracemalloc


def partition_labels(s):
    last = {letter: i for i, letter in enumerate(s)}
    sizes, start, end = [], 0, 0
    for i, letter in enumerate(s):
        end = max(end, last[letter])
        if i == end:
            sizes.append(end - start + 1)
            start = i + 1
    return sizes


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
            partition_labels(s)
            tracemalloc.start()
            answer = partition_labels(s)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = partition_labels(s)
        print("R" + (" " + " ".join(map(str, answer)) if answer else ""))


if __name__ == "__main__":
    main()
