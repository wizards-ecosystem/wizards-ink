import heapq
import sys


def min_interval(intervals, queries):
    by_left = sorted(intervals)
    answer = [-1] * len(queries)
    open_heap, taken = [], 0
    for i in sorted(range(len(queries)), key=queries.__getitem__):
        point = queries[i]
        while taken < len(by_left) and by_left[taken][0] <= point:
            left, right = by_left[taken]
            heapq.heappush(open_heap, (right - left + 1, right))
            taken += 1
        while open_heap and open_heap[0][1] < point:
            heapq.heappop(open_heap)
        if open_heap:
            answer[i] = open_heap[0][0]
    return answer


def read_pairs(values, cursor):
    assert cursor < len(values)
    count = values[cursor]
    cursor += 1
    assert 0 <= count and 2 * count <= len(values) - cursor
    pairs = [[values[cursor + 2 * k], values[cursor + 2 * k + 1]] for k in range(count)]
    return pairs, cursor + 2 * count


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
        intervals, cursor = read_pairs(numbers, 0)
        queries, cursor = read_vector(numbers, cursor)
        assert cursor == len(numbers)
        answer = min_interval(intervals, queries)
        print("R" + (" " + " ".join(map(str, answer)) if answer else ""))


if __name__ == "__main__":
    main()
