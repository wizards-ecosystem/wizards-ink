import sys


def insert_interval(intervals, added):
    left, right = added
    answer = []
    index = 0
    while index < len(intervals) and intervals[index][1] < left:
        answer.append(intervals[index])
        index += 1
    while index < len(intervals) and intervals[index][0] <= right:
        left, right = min(left, intervals[index][0]), max(right, intervals[index][1])
        index += 1
    answer.append((left, right))
    answer.extend(intervals[index:])
    return answer


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert all(str(value) == token for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert len(numbers) >= 3
        count = numbers[2]
        assert count >= 0 and 2 * count == len(numbers) - 3
        pairs = list(zip(numbers[3:3 + count], numbers[3 + count:]))
        added = tuple(numbers[:2])
        assert parameter == 0
        answer = insert_interval(pairs, added)
        flat = [len(answer), *[v for pair in answer for v in pair]]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
