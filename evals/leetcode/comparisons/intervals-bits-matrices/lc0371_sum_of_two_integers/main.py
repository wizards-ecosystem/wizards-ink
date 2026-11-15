import sys


MASK, SIGN = 0xFFFFFFFF, 0x80000000


def get_sum(a, b):
    a, b = a & MASK, b & MASK
    while b:
        a, b = a ^ b, (a & b) << 1 & MASK
    return a if a < SIGN else ~(a ^ MASK)


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert parameter == 0 and len(numbers) == 2
        a, b = numbers
        assert all(-(1 << 31) <= v < (1 << 31) for v in numbers)
        answer = get_sum(a, b)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
