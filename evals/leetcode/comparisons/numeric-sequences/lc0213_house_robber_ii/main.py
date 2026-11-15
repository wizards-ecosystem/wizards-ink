from pathlib import Path
import sys

def rob_interval(numbers, start, end):
    before = best = 0
    for index in range(start, end):
        before, best = best, max(best, before + numbers[index])
    return best


def rob_circle(numbers):
    if len(numbers) == 1:
        return numbers[0]
    return max(rob_interval(numbers, 0, len(numbers) - 1),
               rob_interval(numbers, 1, len(numbers)))


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = rob_circle(numbers)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
