import sys
from collections import deque


def max_sliding_window(numbers, width):
    candidates = deque()
    answer = []
    for index, value in enumerate(numbers):
        if candidates and candidates[0] <= index - width:
            candidates.popleft()
        while candidates and numbers[candidates[-1]] <= value:
            candidates.pop()
        candidates.append(index)
        if index + 1 >= width:
            answer.append(numbers[candidates[0]])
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
        assert numbers and 0 <= numbers[0] <= len(numbers) - 1
        count = numbers[0]
        values = numbers[1:1 + count]
        assert len(numbers) == 1 + count
        answer = max_sliding_window(values, parameter)
        flat = answer
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
