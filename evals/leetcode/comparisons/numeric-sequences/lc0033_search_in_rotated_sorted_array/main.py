from pathlib import Path
import sys

def search(numbers, target):
    low, high = 0, len(numbers) - 1
    while low <= high:
        middle = low + (high - low) // 2
        probe = numbers[middle]
        if probe == target:
            return middle
        if numbers[low] <= probe:
            if numbers[low] <= target < probe:
                high = middle - 1
            else:
                low = middle + 1
        elif probe < target <= numbers[high]:
            low = middle + 1
        else:
            high = middle - 1
    return None


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        answer = search(numbers, parameter)
        flat = None if answer is None else [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
