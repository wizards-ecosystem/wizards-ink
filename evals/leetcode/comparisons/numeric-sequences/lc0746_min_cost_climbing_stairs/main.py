from pathlib import Path
import sys

def min_cost(numbers):
    previous = current = 0
    for step in range(2, len(numbers) + 1):
        previous, current = current, min(current + numbers[step - 1],
                                         previous + numbers[step - 2])
    return current


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = min_cost(numbers)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
