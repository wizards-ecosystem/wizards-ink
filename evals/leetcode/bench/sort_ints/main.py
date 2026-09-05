# WZAUDIT: bench sort_ints twin (Python). Same LCG, list.sort(), same checksum line as main.wzi.


def next_state(state):
    return (state * 48271) % 2147483647


def main():
    n = 1_000_000
    modulus = 1_000_000_007
    values = [0] * n
    state = 12345
    for i in range(n):
        state = next_state(state)
        values[i] = state
    values.sort()
    checksum = 0
    for v in values:
        checksum = (checksum * 31 + v) % modulus
    last = n - 1
    print(f"sort_ints n={n} first={values[0]} last={values[last]} checksum={checksum}")


main()
