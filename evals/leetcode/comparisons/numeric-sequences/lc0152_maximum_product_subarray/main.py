from pathlib import Path
import sys

def maximum_product(numbers):
    smallest = largest = best = numbers[0]
    for index in range(1, len(numbers)):
        value = numbers[index]
        extend_smallest, extend_largest = smallest * value, largest * value
        smallest = min(value, extend_smallest, extend_largest)
        largest = max(value, extend_smallest, extend_largest)
        best = max(best, largest)
    return best


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = maximum_product(numbers)
        flat = [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
