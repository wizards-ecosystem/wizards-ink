from pathlib import Path
import sys

def trap(numbers):
    low, high = 0, len(numbers) - 1
    left_max = right_max = water = 0
    while low < high:
        if numbers[low] < numbers[high]:
            left_max = max(left_max, numbers[low])
            water += left_max - numbers[low]
            low += 1
        else:
            right_max = max(right_max, numbers[high])
            water += right_max - numbers[high]
            high -= 1
    return water


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = trap(numbers)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
