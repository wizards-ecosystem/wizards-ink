from pathlib import Path
import sys

def climb_stairs(stairs):
    previous = current = 1
    for _ in range(1, stairs):
        previous, current = current, previous + current
    return current


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if numbers:
            raise ValueError("LC70 payload must be empty")
        answer = climb_stairs(parameter)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
