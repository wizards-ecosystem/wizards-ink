import sys


INT_MAX, INT_MIN = 2 ** 31 - 1, -2 ** 31


def reverse(x):
    sign, limit = (-1, -INT_MIN) if x < 0 else (1, INT_MAX)
    x, reversed_digits = abs(x), 0
    while x:
        x, digit = divmod(x, 10)
        if reversed_digits > (limit - digit) // 10:
            return 0
        reversed_digits = reversed_digits * 10 + digit
    return sign * reversed_digits


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert parameter == 0 and len(numbers) == 1
        n = numbers[0]
        assert -(1 << 31) <= n < (1 << 31)
        answer = reverse(n)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
