import json
import sys
import tracemalloc


def ladder_length(begin_word, end_word, word_list):
    if end_word not in word_list:
        return 0
    buckets = {}
    for word in word_list:
        for i in range(len(word)):
            buckets.setdefault(word[:i] + "*" + word[i + 1:], []).append(word)
    seen, frontier, length = {begin_word}, [begin_word], 1
    while frontier:
        length += 1
        following = []
        for word in frontier:
            for i in range(len(word)):
                for neighbour in buckets.pop(word[:i] + "*" + word[i + 1:], []):
                    if neighbour == end_word:
                        return length
                    if neighbour not in seen:
                        seen.add(neighbour)
                        following.append(neighbour)
        frontier = following
    return 0


def read_strings(numbers, cursor, count):
    texts = []
    for _ in range(count):
        assert cursor < len(numbers)
        length = numbers[cursor]
        cursor += 1
        assert 0 <= length <= len(numbers) - cursor
        texts.append("".join(map(chr, numbers[cursor:cursor + length])))
        cursor += length
    return texts, cursor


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
        assert parameter == 0
        (begin_word, end_word), cursor = read_strings(numbers, 0, 2)
        assert cursor < len(numbers) and numbers[cursor] >= 0
        word_list, cursor = read_strings(numbers, cursor + 1, numbers[cursor])
        assert cursor == len(numbers)
        if observe:
            ladder_length(begin_word, end_word, word_list)
            tracemalloc.start()
            answer = ladder_length(begin_word, end_word, word_list)
            after, peak = tracemalloc.get_traced_memory()
            tracemalloc.stop()
            print(json.dumps({"case": index, "current_tracked_bytes": after,
                  "peak_tracked_bytes": peak,
                  "boundary": "solver after input construction; one unmeasured warmup; tracemalloc traced bytes, not process RSS"}), file=sys.stderr)
        else:
            answer = ladder_length(begin_word, end_word, word_list)
        print(f"R {answer}")


if __name__ == "__main__":
    main()
