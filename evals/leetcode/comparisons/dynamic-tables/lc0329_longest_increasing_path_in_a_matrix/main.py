import json
import sys
import tracemalloc

STEPS = ((-1, 0), (1, 0), (0, -1), (0, 1))


def longest_increasing_path(matrix):
    rows, cols = len(matrix), len(matrix[0])
    higher = [[0] * cols for _ in range(rows)]
    layer = []
    for r in range(rows):
        for c in range(cols):
            higher[r][c] = sum(0 <= r + dr < rows and 0 <= c + dc < cols and matrix[r + dr][c + dc] > matrix[r][c]
                               for dr, dc in STEPS)
            if higher[r][c] == 0:
                layer.append((r, c))
    length = 0
    while layer:
        length += 1
        following = []
        for r, c in layer:
            for dr, dc in STEPS:
                nr, nc = r + dr, c + dc
                if 0 <= nr < rows and 0 <= nc < cols and matrix[nr][nc] < matrix[r][c]:
                    higher[nr][nc] -= 1
                    if higher[nr][nc] == 0:
                        following.append((nr, nc))
        layer = following
    return length


def read_matrix(values):
    assert len(values) >= 2
    rows, cols = values[0], values[1]
    assert rows > 0 and cols > 0 and rows * cols == len(values) - 2
    return [values[2 + r * cols:2 + (r + 1) * cols] for r in range(rows)]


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
        matrix = read_matrix(numbers)
        if observe:
            longest_increasing_path(matrix)
            tracemalloc.start()
            answer = longest_increasing_path(matrix)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = longest_increasing_path(matrix)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
