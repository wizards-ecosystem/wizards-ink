import sys


def num_distinct(s, t):
    ways = [1] + [0] * len(t)
    for letter in s:
        for j in range(len(t), 0, -1):
            if t[j - 1] == letter:
                ways[j] += ways[j - 1]
    return ways[len(t)]


def read_string(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return "".join(map(chr, values[cursor:cursor + size])), cursor + size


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
        s, cursor = read_string(numbers, 0)
        t, cursor = read_string(numbers, cursor)
        assert cursor == len(numbers)
        answer = num_distinct(s, t)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
