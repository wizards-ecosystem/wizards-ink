import json
import sys
import tracemalloc


def reverse_bits(n):
    reversed_bits = 0
    for _ in range(32):
        reversed_bits = reversed_bits << 1 | n & 1
        n >>= 1
    return reversed_bits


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
        assert 0 <= n < (1 << 32)
        if observe:
            reverse_bits(n)
            tracemalloc.start()
            answer = reverse_bits(n)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = reverse_bits(n)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
