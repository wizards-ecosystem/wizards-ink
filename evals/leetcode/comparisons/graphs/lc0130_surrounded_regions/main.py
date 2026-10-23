import json
import sys
import tracemalloc


def solve(board):
    rows, cols = len(board), len(board[0])
    safe = [[False] * cols for _ in range(rows)]
    stack = []
    for r in range(rows):
        for c in range(cols):
            if (r in (0, rows - 1) or c in (0, cols - 1)) and board[r][c] == "O":
                safe[r][c] = True
                stack.append((r, c))
    while stack:
        r, c = stack.pop()
        for y, x in ((r - 1, c), (r + 1, c), (r, c - 1), (r, c + 1)):
            if 0 <= y < rows and 0 <= x < cols and not safe[y][x] and board[y][x] == "O":
                safe[y][x] = True
                stack.append((y, x))
    for r in range(rows):
        for c in range(cols):
            if not safe[r][c]:
                board[r][c] = "X"


def read_grid(numbers):
    assert len(numbers) >= 2
    rows, cols = numbers[0], numbers[1]
    assert rows > 0 and cols > 0 and rows * cols == len(numbers) - 2
    return [numbers[2 + r * cols:2 + (r + 1) * cols] for r in range(rows)]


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
        grid = read_grid(numbers)
        board = [[chr(cell) for cell in row] for row in grid]
        if observe:
            solve([row.copy() for row in board])
            tracemalloc.start()
            solve(board)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            solve(board)
        print(" ".join(map(str, ["R", len(board), len(board[0]), *[ord(cell) for row in board for cell in row]])))


if __name__ == "__main__":
    main()
