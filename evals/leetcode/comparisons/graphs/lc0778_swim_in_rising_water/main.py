import heapq
import json
import sys
import tracemalloc


def swim_in_water(grid):
    n = len(grid)
    seen = [[False] * n for _ in range(n)]
    seen[0][0] = True
    frontier = [(grid[0][0], 0, 0)]
    level = 0
    while frontier:
        height, r, c = heapq.heappop(frontier)
        level = max(level, height)
        if r == c == n - 1:
            break
        for y, x in ((r - 1, c), (r + 1, c), (r, c - 1), (r, c + 1)):
            if 0 <= y < n and 0 <= x < n and not seen[y][x]:
                seen[y][x] = True
                heapq.heappush(frontier, (grid[y][x], y, x))
    return level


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
            swim_in_water(grid)
            tracemalloc.start()
            answer = swim_in_water(grid)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = swim_in_water(grid)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
