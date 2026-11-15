from pathlib import Path
import sys

def hours_needed(numbers, speed):
    return sum((value + speed - 1) // speed for value in numbers)


def min_eating_speed(numbers, hours):
    if hours < len(numbers):
        return None
    low, high = 1, max(numbers, default=1)
    while low < high:
        middle = low + (high - low) // 2
        if hours_needed(numbers, middle) <= hours:
            high = middle
        else:
            low = middle + 1
    return low


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        answer = min_eating_speed(numbers, parameter)
        flat = None if answer is None else [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
