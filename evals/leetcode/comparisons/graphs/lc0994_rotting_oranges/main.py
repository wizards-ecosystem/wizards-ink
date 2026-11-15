import sys


def oranges_rotting(grid):
    cells = [row.copy() for row in grid]
    rows, cols = len(cells), len(cells[0])
    fresh = sum(row.count(1) for row in cells)
    frontier = [(r, c) for r in range(rows) for c in range(cols) if cells[r][c] == 2]
    minutes = 0
    while fresh and frontier:
        minutes += 1
        following = []
        for y, x in frontier:
            for dy, dx in ((-1, 0), (1, 0), (0, -1), (0, 1)):
                ny, nx = y + dy, x + dx
                if 0 <= ny < rows and 0 <= nx < cols and cells[ny][nx] == 1:
                    cells[ny][nx] = 2
                    fresh -= 1
                    following.append((ny, nx))
        frontier = following
    return minutes if fresh == 0 else -1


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
        answer = oranges_rotting(grid)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
