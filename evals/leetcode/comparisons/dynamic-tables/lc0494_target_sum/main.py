import json
import sys
import tracemalloc


def find_target_sum_ways(nums, target):
    total = sum(nums)
    if abs(target) > total:
        return 0
    ways = [0] * (2 * total + 1)
    ways[total] = 1
    for num in nums:
        following = [0] * (2 * total + 1)
        for at, count in enumerate(ways):
            if count:
                following[at + num] += count
                following[at - num] += count
        ways = following
    return ways[total + target]


def read_vector(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return values[cursor:cursor + size], cursor + size


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        target, numbers = parsed[0], parsed[1:]
        nums, cursor = read_vector(numbers, 0)
        assert cursor == len(numbers)
        if observe:
            find_target_sum_ways(nums, target)
            tracemalloc.start()
            answer = find_target_sum_ways(nums, target)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = find_target_sum_ways(nums, target)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
