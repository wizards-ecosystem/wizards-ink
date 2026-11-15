from pathlib import Path
import sys

def two_sum(numbers, target):
    seen = {}
    for i, value in enumerate(numbers):
        needed = target - value
        if needed in seen:
            return (seen[needed], i)
        seen[value] = i
    return None


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        answer = two_sum(numbers, parameter)
        flat = None if answer is None else list(answer)
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
