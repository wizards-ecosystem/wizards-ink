import sys


def merge_intervals(intervals):
    ordered = sorted(intervals)
    left, right = ordered[0]
    answer = []
    for start, end in ordered:
        if start <= right:
            right = max(right, end)
        else:
            answer.append((left, right))
            left, right = start, end
    answer.append((left, right))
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
        assert len(numbers) >= 1
        count = numbers[0]
        assert count >= 0 and 2 * count == len(numbers) - 1
        pairs = list(zip(numbers[1:1 + count], numbers[1 + count:]))
        assert parameter == 0
        answer = merge_intervals(pairs)
        flat = [len(answer), *[v for pair in answer for v in pair]]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
