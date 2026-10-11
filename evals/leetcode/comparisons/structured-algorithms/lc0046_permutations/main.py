import json
import sys
import tracemalloc


def permutations(values):
    answers, path, used = [], [], [False] * len(values)
    def visit():
        if len(path) == len(values):
            answers.append(path.copy())
            return
        for index, value in enumerate(values):
            if not used[index]:
                used[index] = True
                path.append(value)
                visit()
                path.pop()
                used[index] = False
    visit()
    return answers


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
        assert cursor == len(numbers)
        if observe:
            permutations(values)
            tracemalloc.start()
            answer = permutations(values)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = permutations(values)
        flat = [len(answer)]
        for row in answer:
            flat.extend((len(row), *row))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
