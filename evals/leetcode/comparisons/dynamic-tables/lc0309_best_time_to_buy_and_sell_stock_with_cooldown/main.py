import sys


def max_profit(prices):
    held, sold, resting = -prices[0], 0, 0
    for price in prices:
        held, sold, resting = max(held, resting - price), held + price, max(resting, sold)
    return max(sold, resting)


def read_vector(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return values[cursor:cursor + size], cursor + size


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
        prices, cursor = read_vector(numbers, 0)
        assert cursor == len(numbers)
        answer = max_profit(prices)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
