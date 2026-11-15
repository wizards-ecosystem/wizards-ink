import sys


def reverse_bits(n):
    reversed_bits = 0
    for _ in range(32):
        reversed_bits = reversed_bits << 1 | n & 1
        n >>= 1
    return reversed_bits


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
        assert 0 <= n < (1 << 32)
        answer = reverse_bits(n)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
