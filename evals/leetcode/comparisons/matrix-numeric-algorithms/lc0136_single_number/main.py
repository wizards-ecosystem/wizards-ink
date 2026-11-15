import sys


def single_number(numbers):
    answer = 0
    for number in numbers:
        answer ^= number
    return answer


def main():
    assert len(sys.argv) == 2
    with open(sys.argv[1], encoding="utf-8") as stream:
        lines = stream.read().splitlines()
    for line in lines:
        tokens = line.split(" ")
        parsed = [int(token) for token in tokens]
        assert all(str(value) == token for value, token in zip(parsed, tokens))
        parameter, numbers = parsed[0], parsed[1:]
        assert numbers and 0 <= numbers[0] <= len(numbers) - 1
        count = numbers[0]
        values = numbers[1:1 + count]
        assert len(numbers) == 1 + count
        assert parameter == 0
        answer = single_number(values)
        flat = [answer]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
