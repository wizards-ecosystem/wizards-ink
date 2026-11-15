from pathlib import Path
import sys

def longest_consecutive(numbers):
    present = set(numbers)
    best = 0
    for start in present:
        if start - 1 in present:
            continue
        length = 1
        while start + length in present:
            length += 1
        best = max(best, length)
    return best


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = longest_consecutive(numbers)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
