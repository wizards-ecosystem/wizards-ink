import heapq
import sys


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
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert parameter == 0
        grid = read_grid(numbers)
        answer = swim_in_water(grid)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
