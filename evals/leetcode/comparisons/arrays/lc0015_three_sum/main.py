from pathlib import Path
import sys

def three_sum(numbers):
    xs = sorted(numbers)
    triples = []
    for i, value in enumerate(xs):
        if value > 0:
            break
        if i and value == xs[i - 1]:
            continue
        lo, hi = i + 1, len(xs) - 1
        while lo < hi:
            total = value + xs[lo] + xs[hi]
            if total < 0:
                lo += 1
            elif total > 0:
                hi -= 1
            else:
                triples.append((value, xs[lo], xs[hi]))
                lo += 1
                hi -= 1
                while lo < hi and xs[lo] == xs[lo - 1]:
                    lo += 1
                while lo < hi and xs[hi] == xs[hi + 1]:
                    hi -= 1
    return triples


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter != 0:
            raise ValueError("unused parameter must be zero")
        answer = three_sum(numbers)
        flat = [value for triple in answer for value in triple]
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
