import json
import sys
import tracemalloc


INT_MAX, INT_MIN = 2 ** 31 - 1, -2 ** 31


def reverse(x):
    sign, limit = (-1, -INT_MIN) if x < 0 else (1, INT_MAX)
    x, reversed_digits = abs(x), 0
    while x:
        x, digit = divmod(x, 10)
        if reversed_digits > (limit - digit) // 10:
            return 0
        reversed_digits = reversed_digits * 10 + digit
    return sign * reversed_digits


def main():
    assert len(sys.argv) == 2 or len(sys.argv) == 3 and sys.argv[2] == "--observe"
    observe = len(sys.argv) == 3
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for index, line in enumerate(lines):
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert parameter == 0 and len(numbers) == 1
        n = numbers[0]
        assert -(1 << 31) <= n < (1 << 31)
        if observe:
            reverse(n)
            tracemalloc.start()
            answer = reverse(n)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = reverse(n)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
