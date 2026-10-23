import json
import sys
import tracemalloc


def set_zeroes(matrix):
    rows, cols = len(matrix), len(matrix[0])
    first_row_zero = 0 in matrix[0]
    first_col_zero = any(row[0] == 0 for row in matrix)
    for r in range(1, rows):
        for c in range(1, cols):
            if matrix[r][c] == 0:
                matrix[r][0] = matrix[0][c] = 0
    for r in range(1, rows):
        for c in range(1, cols):
            if matrix[r][0] == 0 or matrix[0][c] == 0:
                matrix[r][c] = 0
    if first_row_zero:
        for c in range(cols):
            matrix[0][c] = 0
    if first_col_zero:
        for row in matrix:
            row[0] = 0


def read_matrix(values, cursor):
    assert cursor + 2 <= len(values)
    rows, cols = values[cursor], values[cursor + 1]
    cursor += 2
    assert rows > 0 and cols > 0 and rows * cols <= len(values) - cursor
    matrix = [values[cursor + r * cols:cursor + (r + 1) * cols] for r in range(rows)]
    return matrix, cursor + rows * cols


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
        matrix, cursor = read_matrix(numbers, 0)
        assert cursor == len(numbers)
        if observe:
            set_zeroes([row.copy() for row in matrix])
            tracemalloc.start()
            set_zeroes(matrix)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            set_zeroes(matrix)
        flat = [len(matrix)]
        for row in matrix:
            flat += [len(row), *row]
        print("R " + " ".join(map(str, flat)))


if __name__ == "__main__":
    main()
