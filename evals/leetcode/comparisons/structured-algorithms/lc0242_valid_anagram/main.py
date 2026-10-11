import json
import sys
import tracemalloc


def is_anagram(first, second):
    if len(first) != len(second):
        return False
    counts = [0] * 26
    for char in first:
        counts[ord(char) - 97] += 1
    for char in second:
        counts[ord(char) - 97] -= 1
    return all(count == 0 for count in counts)


def read_vector(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return values[cursor:cursor + size], cursor + size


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
        values, cursor = read_vector(numbers, 0)
        other, cursor = read_vector(numbers, cursor)
        assert cursor == len(numbers)
        first, second = "".join(map(chr, values)), "".join(map(chr, other))
        if observe:
            is_anagram(first, second)
            tracemalloc.start()
            answer = is_anagram(first, second)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = is_anagram(first, second)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
