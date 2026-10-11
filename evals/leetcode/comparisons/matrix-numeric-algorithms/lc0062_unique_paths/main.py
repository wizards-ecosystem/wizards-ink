# WZAUDIT: original numeric/matrix solver with strict integer transport.

import json
import sys
import tracemalloc


def unique_paths(rows, columns):
    width, height = min(rows, columns), max(rows, columns)
    ways = [1] * width
    for _ in range(1, height):
        for col in range(1, width):
            ways[col] += ways[col - 1]
    return ways[-1]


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
        assert len(numbers) == 1
        if observe:
            unique_paths(parameter, numbers[0])
            tracemalloc.start()
            answer = unique_paths(parameter, numbers[0])
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = unique_paths(parameter, numbers[0])
        flat = [answer]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
