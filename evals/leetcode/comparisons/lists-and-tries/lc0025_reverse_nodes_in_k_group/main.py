import sys


class ListNode:
    def __init__(self, val=0, next=None):
        self.val = val
        self.next = next


def reverse_k_group(head, k):
    dummy = ListNode(0, head)
    tail = dummy
    while True:
        probe = tail
        for _ in range(k):
            probe = probe.next
            if probe is None:
                return dummy.next
        start, rest = tail.next, probe.next
        previous, current = rest, start
        while current is not rest:
            current.next, previous, current = previous, current, current.next
        tail.next, tail = previous, start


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
        values, cursor = read_vector(numbers, 0)
        assert cursor == len(numbers)
        answer = reverse_k_group(build(values), parameter)
        flat = []
        while answer:
            flat.append(answer.val)
            answer = answer.next
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
