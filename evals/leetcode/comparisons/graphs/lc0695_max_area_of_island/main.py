import json
import sys
import tracemalloc


def max_area_of_island(grid):
    land = [row.copy() for row in grid]
    rows, cols = len(land), len(land[0])
    best = 0
    for r in range(rows):
        for c in range(cols):
            if land[r][c] != 1:
                continue
            land[r][c] = 0
            stack, area = [(r, c)], 0
            while stack:
                y, x = stack.pop()
                area += 1
                for dy, dx in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                    ny, nx = y + dy, x + dx
                    if 0 <= ny < rows and 0 <= nx < cols and land[ny][nx] == 1:
                        land[ny][nx] = 0
                        stack.append((ny, nx))
            best = max(best, area)
    return best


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
            max_area_of_island(grid)
            tracemalloc.start()
            answer = max_area_of_island(grid)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = max_area_of_island(grid)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
