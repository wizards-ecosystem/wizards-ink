import sys


def spiral_order(matrix):
    top, bottom, left, right = 0, len(matrix), 0, len(matrix[0])
    answer = []
    while top < bottom and left < right:
        answer.extend(matrix[top][left:right])
        top += 1
        answer.extend(matrix[row][right - 1] for row in range(top, bottom))
        right -= 1
        if top < bottom:
            answer.extend(matrix[bottom - 1][col] for col in range(right - 1, left - 1, -1))
            bottom -= 1
        if left < right:
            answer.extend(matrix[row][left] for row in range(bottom - 1, top - 1, -1))
            left += 1
    return answer


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert all(str(value) == token for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert len(numbers) >= 2
        rows, cols = numbers[:2]
        assert rows > 0 and cols > 0 and rows * cols == len(numbers) - 2
        matrix = [numbers[2 + r * cols:2 + (r + 1) * cols] for r in range(rows)]
        assert parameter == 0
        answer = spiral_order(matrix)
        flat = answer
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
