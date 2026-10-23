import json
import sys
import tracemalloc


MASK, SIGN = 0xFFFFFFFF, 0x80000000


def get_sum(a, b):
    a, b = a & MASK, b & MASK
    while b:
        a, b = a ^ b, (a & b) << 1 & MASK
    return a if a < SIGN else ~(a ^ MASK)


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
        assert parameter == 0 and len(numbers) == 2
        a, b = numbers
        assert all(-(1 << 31) <= v < (1 << 31) for v in numbers)
        if observe:
            get_sum(a, b)
            tracemalloc.start()
            answer = get_sum(a, b)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = get_sum(a, b)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
