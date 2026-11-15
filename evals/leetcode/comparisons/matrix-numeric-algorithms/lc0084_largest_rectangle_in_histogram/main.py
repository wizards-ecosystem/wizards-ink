import sys


def largest_rectangle_area(heights):
    rising = []
    best = 0
    for right in range(len(heights) + 1):
        height = heights[right] if right < len(heights) else 0
        while rising and heights[rising[-1]] >= height:
            top = rising.pop()
            left = rising[-1] if rising else -1
            best = max(best, heights[top] * (right - left - 1))
        rising.append(right)
    return best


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
        assert parameter == 0
        answer = largest_rectangle_area(values)
        flat = [answer]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
