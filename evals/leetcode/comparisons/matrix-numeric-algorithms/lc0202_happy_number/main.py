import sys


def squared_digits(number):
    total = 0
    while number:
        number, digit = divmod(number, 10)
        total += digit * digit
    return total


def is_happy(number):
    slow = fast = number
    while True:
        slow = squared_digits(slow)
        fast = squared_digits(squared_digits(fast))
        if slow == fast:
            return slow == 1


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert all(str(value) == token for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert not numbers
        answer = is_happy(parameter)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
