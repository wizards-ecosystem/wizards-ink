# WZAUDIT: original numeric/matrix solver with strict integer transport.

import json
import sys
import tracemalloc


def num_islands(grid):
    sea = [row.copy() for row in grid]
    rows, columns = len(sea), len(sea[0])
    count = 0
    for r in range(rows):
        for c in range(columns):
            if sea[r][c] != "1":
                continue
            count += 1
            sea[r][c] = "0"
            stack = [(r, c)]
            while stack:
                y, x = stack.pop()
                for dy, dx in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                    ny, nx = y + dy, x + dx
                    if 0 <= ny < rows and 0 <= nx < columns and sea[ny][nx] == "1":
                        sea[ny][nx] = "0"
                        stack.append((ny, nx))
    return count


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
        assert all(v in (0, 1) for row in matrix for v in row)
        matrix = [[str(v) for v in row] for row in matrix]
        assert parameter == 0
        if observe:
            num_islands(matrix)
            tracemalloc.start()
            answer = num_islands(matrix)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = num_islands(matrix)
        flat = [answer]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
