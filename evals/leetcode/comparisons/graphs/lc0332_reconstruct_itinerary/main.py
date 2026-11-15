import sys


def find_itinerary(tickets):
    departures = {}
    for start, end in sorted(tickets, reverse=True):
        departures.setdefault(start, []).append(end)
    route, stack = [], ["JFK"]
    while stack:
        if departures.get(stack[-1]):
            stack.append(departures[stack[-1]].pop())
        else:
            route.append(stack.pop())
    return route[::-1]


def read_tickets(numbers):
    assert numbers and numbers[0] >= 0 and len(numbers) == 1 + 6 * numbers[0]
    letters = "".join(map(chr, numbers[1:]))
    return [[letters[i:i + 3], letters[i + 3:i + 6]] for i in range(0, len(letters), 6)]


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
        tickets = read_tickets(numbers)
        answer = find_itinerary(tickets)
        print(" ".join(map(str, ["R", len(answer), *[ord(letter) for name in answer for letter in name]])))


if __name__ == "__main__":
    main()
