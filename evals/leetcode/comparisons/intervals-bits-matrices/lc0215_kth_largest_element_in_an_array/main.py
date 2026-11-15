import heapq
import sys


def find_kth_largest(nums, k):
    largest = []
    for value in nums:
        heapq.heappush(largest, value)
        if len(largest) > k:
            heapq.heappop(largest)
    return largest[0]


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
        k, numbers = parsed[0], parsed[1:]
        nums, cursor = read_vector(numbers, 0)
        assert cursor == len(numbers)
        answer = find_kth_largest(nums, k)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
