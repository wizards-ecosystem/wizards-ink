import sys


def car_fleet(positions, speeds, target):
    cars = sorted(zip(positions, speeds), reverse=True)
    fleets, last_arrival = 0, 0.0
    for position, speed in cars:
        arrival = (target - position) / speed
        if arrival > last_arrival:
            fleets += 1
            last_arrival = arrival
    return fleets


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
        assert len(numbers) - cursor == len(values)
        speeds = numbers[cursor:]
        answer = car_fleet(values, speeds, parameter)
        flat = [int(answer)]
        print("R" + (" " + " ".join(map(str, flat)) if flat else ""))


if __name__ == "__main__":
    main()
