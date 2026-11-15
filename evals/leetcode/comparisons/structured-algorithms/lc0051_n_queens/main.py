import sys


def solve_n_queens(size):
    answers, path = [], []
    columns, rising, falling = set(), set(), set()
    def visit(row):
        if row == size:
            answers.append(["." * col + "Q" + "." * (size - col - 1) for col in path])
            return
        for col in range(size):
            if col in columns or row + col in rising or row - col in falling:
                continue
            columns.add(col)
            rising.add(row + col)
            falling.add(row - col)
            path.append(col)
            visit(row + 1)
            path.pop()
            falling.remove(row - col)
            rising.remove(row + col)
            columns.remove(col)
    visit(0)
    return answers


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert not numbers
        answer = solve_n_queens(parameter)
        flat = [len(answer)]
        for board in answer:
            flat.append(len(board))
            for row in board:
                flat.extend((len(row), *map(ord, row)))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
