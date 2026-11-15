from pathlib import Path
import sys

def two_sum_sorted(numbers, target):
    lo, hi = 0, len(numbers) - 1
    while lo < hi:
        total = numbers[lo] + numbers[hi]
        if total == target:
            return (lo + 1, hi + 1)
        if total < target:
            lo += 1
        else:
            hi -= 1
    return None


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        answer = two_sum_sorted(numbers, parameter)
        flat = None if answer is None else list(answer)
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
