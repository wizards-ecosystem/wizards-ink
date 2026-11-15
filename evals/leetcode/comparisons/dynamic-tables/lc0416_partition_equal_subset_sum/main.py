import sys


def can_partition(nums):
    total = sum(nums)
    if total % 2:
        return False
    half = total // 2
    reachable = [True] + [False] * half
    for num in nums:
        for value in range(half, num - 1, -1):
            reachable[value] = reachable[value] or reachable[value - num]
        if reachable[half]:
            return True
    return False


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
        nums, cursor = read_vector(numbers, 0)
        assert cursor == len(numbers)
        answer = can_partition(nums)
        print(f"R {int(answer)}")


if __name__ == "__main__":
    main()
