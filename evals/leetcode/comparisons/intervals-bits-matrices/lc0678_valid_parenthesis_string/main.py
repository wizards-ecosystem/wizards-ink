import sys


def check_valid_string(s):
    low = high = 0
    for c in s:
        low = low + 1 if c == "(" else max(low - 1, 0)
        high = high - 1 if c == ")" else high + 1
        if high < 0:
            return False
    return low == 0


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
        assert cursor == len(numbers)
        answer = check_valid_string(s)
        print(f"R {int(answer)}")


if __name__ == "__main__":
    main()
