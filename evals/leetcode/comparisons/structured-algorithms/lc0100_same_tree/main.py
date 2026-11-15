import sys


def is_same_tree(first, second):
    if first is None or second is None:
        return first is second
    return first.value == second.value and is_same_tree(first.left, second.left) and is_same_tree(first.right, second.right)


class Tree:
    __slots__ = ("value", "left", "right")
    def __init__(self, value, left=None, right=None):
        self.value, self.left, self.right = value, left, right


def read_tree(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    slots, labels, available = [], [], 1
    for _ in range(size):
        assert available and cursor < len(values)
        tag = values[cursor]
        cursor += 1
        available -= 1
        if tag == 0:
            slots.append(None)
        else:
            assert tag == 1 and cursor < len(values)
            slots.append(len(labels))
            labels.append(values[cursor])
            cursor += 1
            available += 2
    assert not size or slots[0] is not None and slots[-1] is not None
    nodes = [None] * len(labels)
    for index in range(len(labels) - 1, -1, -1):
        children = [nodes[slots[s]] if s < size and slots[s] is not None else None for s in (2 * index + 1, 2 * index + 2)]
        nodes[index] = Tree(labels[index], *children)
    return (nodes[0] if nodes else None), cursor


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert parsed and all(str(value) == token and -(1 << 63) <= value < (1 << 63) for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        first, cursor = read_tree(numbers, 0)
        second, cursor = read_tree(numbers, cursor)
        assert cursor == len(numbers)
        answer = is_same_tree(first, second)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
