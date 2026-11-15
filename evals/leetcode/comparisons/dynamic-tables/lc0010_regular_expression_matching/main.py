import sys


def is_match(s, p):
    matches = [[False] * (len(p) + 1) for _ in range(len(s) + 1)]
    matches[len(s)][len(p)] = True
    for i in range(len(s), -1, -1):
        for j in range(len(p) - 1, -1, -1):
            first = i < len(s) and p[j] in (s[i], ".")
            if j + 1 < len(p) and p[j + 1] == "*":
                matches[i][j] = matches[i][j + 2] or first and matches[i + 1][j]
            else:
                matches[i][j] = first and matches[i + 1][j + 1]
    return matches[0][0]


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
        p, cursor = read_string(numbers, cursor)
        assert cursor == len(numbers)
        answer = is_match(s, p)
        print(f"R {int(answer)}")


if __name__ == "__main__":
    main()
