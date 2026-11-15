from pathlib import Path
import sys

def coin_change(numbers, amount):
    if amount < 0:
        return None
    fewest = [None] * (amount + 1)
    fewest[0] = 0
    for total in range(1, amount + 1):
        best = None
        for coin in numbers:
            if coin <= total and fewest[total - coin] is not None:
                candidate = fewest[total - coin] + 1
                best = candidate if best is None else min(best, candidate)
        fewest[total] = best
    return fewest[amount]


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        answer = coin_change(numbers, parameter)
        flat = None if answer is None else [answer]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
