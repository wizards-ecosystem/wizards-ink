import sys


def hamming_weight(n):
    count = 0
    while n:
        n &= n - 1
        count += 1
    return count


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
        answer = hamming_weight(n)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
