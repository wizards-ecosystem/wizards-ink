from pathlib import Path
import sys

def top_k_frequent(numbers, k):
    counts = {}
    for value in numbers:
        counts[value] = counts.get(value, 0) + 1
    buckets = [[] for _ in range(len(numbers) + 1)]
    for value, count in counts.items():
        buckets[count].append(value)
    answer = []
    for count in range(len(numbers), 0, -1):
        for value in buckets[count]:
            if len(answer) == k:
                return answer
            answer.append(value)
    return answer


def main():
    if len(sys.argv) != 2:
        raise ValueError("usage: main.py CASES")
    rows = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    for line in rows:
        parameter, *numbers = map(int, line.split())
        if parameter < 0:
            raise ValueError("negative k outside extension")
        answer = top_k_frequent(numbers, parameter)
        flat = answer
        print("R none" if flat is None else "R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
