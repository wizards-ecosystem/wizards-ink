import sys


def count_bits(number):
    answer = [0] * (number + 1)
    for index in range(1, number + 1):
        answer[index] = answer[index >> 1] + (index & 1)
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
        assert not numbers
        answer = count_bits(parameter)
        flat = answer
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
