from pathlib import Path
import sys

def daily_temperatures(numbers):
    answer = [0] * len(numbers)
    pending = []
    for index, value in enumerate(numbers):
        while pending and numbers[pending[-1]] < value:
            earlier = pending.pop()
            answer[earlier] = index - earlier
        pending.append(index)
    return answer


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = daily_temperatures(numbers)
        flat = answer
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
