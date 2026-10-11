# WZAUDIT: original numeric/matrix solver with strict integer transport.

import json
import sys
import tracemalloc


def search_matrix(matrix, target):
    columns = len(matrix[0])
    low, high = 0, len(matrix) * columns
    while low < high:
        middle = (low + high) // 2
        value = matrix[middle // columns][middle % columns]
        if value == target:
            return True
        if value < target:
            low = middle + 1
        else:
            high = middle
    return False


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
        assert len(numbers) >= 2
        rows, cols = numbers[:2]
        assert rows > 0 and cols > 0 and rows * cols == len(numbers) - 2
        matrix = [numbers[2 + r * cols:2 + (r + 1) * cols] for r in range(rows)]
        if observe:
            search_matrix(matrix, parameter)
            tracemalloc.start()
            answer = search_matrix(matrix, parameter)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = search_matrix(matrix, parameter)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
