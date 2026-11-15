from pathlib import Path
import sys

def product_except_self(numbers):
    answer = [1] * len(numbers)
    prefix = 1
    for i, value in enumerate(numbers):
        answer[i] = prefix
        prefix *= value
    suffix = 1
    for i in range(len(numbers) - 1, -1, -1):
        answer[i] *= suffix
        suffix *= numbers[i]
    return answer


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = product_except_self(numbers)
        flat = answer
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
