# WZAUDIT: original numeric/matrix solver with strict integer transport.

import json
import sys
import tracemalloc


def is_valid_sudoku(board):
    rows, columns, boxes = set(), set(), set()
    for r, row in enumerate(board):
        for c, cell in enumerate(row):
            if cell == ".":
                continue
            box = r // 3 * 3 + c // 3
            if (r, cell) in rows or (c, cell) in columns or (box, cell) in boxes:
                return False
            rows.add((r, cell))
            columns.add((c, cell))
            boxes.add((box, cell))
    return True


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
        assert all(v in (46, *range(49, 58)) for row in matrix for v in row)
        matrix = [[chr(v) for v in row] for row in matrix]
        assert parameter == 0
        if observe:
            is_valid_sudoku(matrix)
            tracemalloc.start()
            answer = is_valid_sudoku(matrix)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = is_valid_sudoku(matrix)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
