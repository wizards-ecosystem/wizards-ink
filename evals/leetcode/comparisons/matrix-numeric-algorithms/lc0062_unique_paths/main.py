import sys


def unique_paths(rows, columns):
    width, height = min(rows, columns), max(rows, columns)
    ways = [1] * width
    for _ in range(1, height):
        for col in range(1, width):
            ways[col] += ways[col - 1]
    return ways[-1]


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert all(str(value) == token for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert len(numbers) == 1
        answer = unique_paths(parameter, numbers[0])
        flat = [answer]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
