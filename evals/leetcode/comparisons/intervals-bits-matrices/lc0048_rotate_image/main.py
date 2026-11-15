import sys


def rotate(matrix):
    n = len(matrix)
    for i in range(n):
        for j in range(i):
            matrix[i][j], matrix[j][i] = matrix[j][i], matrix[i][j]
    for row in matrix:
        row.reverse()


def read_matrix(values, cursor):
    assert cursor + 2 <= len(values)
    rows, cols = values[cursor], values[cursor + 1]
    cursor += 2
    assert rows > 0 and cols > 0 and rows * cols <= len(values) - cursor
    matrix = [values[cursor + r * cols:cursor + (r + 1) * cols] for r in range(rows)]
    return matrix, cursor + rows * cols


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
        matrix, cursor = read_matrix(numbers, 0)
        assert cursor == len(numbers)
        rotate(matrix)
        flat = [len(matrix)]
        for row in matrix:
            flat += [len(row), *row]
        print("R " + " ".join(map(str, flat)))


if __name__ == "__main__":
    main()
