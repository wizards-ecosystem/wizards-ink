import json
import sys
import tracemalloc


def pacific_atlantic(heights):
    rows, cols = len(heights), len(heights[0])
    pacific = [(r, 0) for r in range(rows)] + [(0, c) for c in range(cols)]
    atlantic = [(r, cols - 1) for r in range(rows)] + [(rows - 1, c) for c in range(cols)]
    to_pacific, to_atlantic = uphill_reach(heights, pacific), uphill_reach(heights, atlantic)
    return [[r, c] for r in range(rows) for c in range(cols) if to_pacific[r][c] and to_atlantic[r][c]]


def uphill_reach(heights, shore):
    rows, cols = len(heights), len(heights[0])
    reached = [[False] * cols for _ in range(rows)]
    stack = []
    for r, c in shore:
        if not reached[r][c]:
            reached[r][c] = True
            stack.append((r, c))
    while stack:
        r, c = stack.pop()
        for y, x in ((r - 1, c), (r + 1, c), (r, c - 1), (r, c + 1)):
            if 0 <= y < rows and 0 <= x < cols and not reached[y][x] and heights[y][x] >= heights[r][c]:
                reached[y][x] = True
                stack.append((y, x))
    return reached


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
        if observe:
            pacific_atlantic(grid)
            tracemalloc.start()
            answer = pacific_atlantic(grid)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = pacific_atlantic(grid)
        print(" ".join(map(str, ["R", len(answer), *[v for cell in answer for v in cell]])))


if __name__ == "__main__":
    main()
