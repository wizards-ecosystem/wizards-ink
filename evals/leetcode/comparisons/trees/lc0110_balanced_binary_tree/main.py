import sys

sys.setrecursionlimit(10000)

class TreeNode:
    __slots__ = ("val", "left", "right")

    def __init__(self, val=0, left=None, right=None):
        self.val, self.left, self.right = val, left, right


def is_balanced(root):
    def height(node):
        if node is None:
            return 0
        left = height(node.left)
        if left < 0:
            return -1
        right = height(node.right)
        if right < 0 or abs(left - right) > 1:
            return -1
        return 1 + max(left, right)

    return height(root) >= 0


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
        nodes[index] = TreeNode(labels[index], *children)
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
        assert parameter == 0
        root, cursor = read_tree(numbers, 0)
        assert cursor == len(numbers)
        answer = is_balanced(root)
        print(f"R {int(answer)}")


if __name__ == "__main__":
    main()
