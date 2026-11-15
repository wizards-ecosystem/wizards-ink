import sys


def combination_sum_once(values, target):
    values = sorted(values)
    answers, path = [], []
    def visit(start, remaining):
        if remaining == 0:
            answers.append(path.copy())
            return
        for index in range(start, len(values)):
            value = values[index]
            if value > remaining:
                break
            if index > start and value == values[index - 1]:
                continue
            path.append(value)
            visit(index + 1, remaining - value)
            path.pop()
    visit(0, target)
    return answers


def read_vector(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return values[cursor:cursor + size], cursor + size


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        values, cursor = read_vector(numbers, 0)
        assert cursor == len(numbers)
        answer = combination_sum_once(values, parameter)
        flat = [len(answer)]
        for row in answer:
            flat.extend((len(row), *row))
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
