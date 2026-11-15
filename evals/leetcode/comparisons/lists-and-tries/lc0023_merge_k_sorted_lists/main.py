import heapq
import sys


class ListNode:
    def __init__(self, val=0, next=None):
        self.val = val
        self.next = next


def merge_k_lists(lists):
    pending = [(node.val, i, node) for i, node in enumerate(lists) if node]
    heapq.heapify(pending)
    dummy = tail = ListNode()
    while pending:
        _, i, node = heapq.heappop(pending)
        tail.next = tail = node
        if node.next:
            heapq.heappush(pending, (node.next.val, i, node.next))
    return dummy.next


def read_vector(values, cursor):
    assert cursor < len(values)
    size = values[cursor]
    cursor += 1
    assert 0 <= size <= len(values) - cursor
    return values[cursor:cursor + size], cursor + size


def build(values):
    head = None
    for value in reversed(values):
        head = ListNode(value, head)
    return head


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
        assert numbers and numbers[0] >= 0
        rows, cursor = [], 1
        for _ in range(numbers[0]):
            row, cursor = read_vector(numbers, cursor)
            rows.append(row)
        assert cursor == len(numbers)
        answer = merge_k_lists([build(row) for row in rows])
        flat = []
        while answer:
            flat.append(answer.val)
            answer = answer.next
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
