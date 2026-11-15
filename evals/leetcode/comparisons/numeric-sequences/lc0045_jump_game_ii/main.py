from pathlib import Path
import sys

def min_jumps(numbers):
    jumps = edge = farthest = 0
    for index in range(len(numbers) - 1):
        farthest = max(farthest, index + numbers[index])
        if index == edge:
            jumps += 1
            edge = farthest
    return jumps


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = min_jumps(numbers)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
