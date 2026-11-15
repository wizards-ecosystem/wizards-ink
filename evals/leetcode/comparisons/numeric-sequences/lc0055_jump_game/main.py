from pathlib import Path
import sys

def can_jump(numbers):
    farthest = 0
    for index, value in enumerate(numbers):
        if index > farthest:
            return False
        farthest = max(farthest, index + value)
        if farthest >= len(numbers) - 1:
            return True
    return False


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = can_jump(numbers)
        flat = [int(answer)]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
