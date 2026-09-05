# WZAUDIT: bench two_sum_hash twin (Python). Same LCG, same map pass, same checksum line as main.wzi.


def next_state(state):
    return (state * 48271) % 2147483647


def main():
    n = 1_000_000
    modulus = 1_000_000_007
    target = 1_999_999
    values = [0] * n
    state = 12345
    for i in range(n):
        state = next_state(state)
        values[i] = state % 2_000_000
    seen = {}
    matches = 0
    checksum = 0
    for i in range(n):
        value = values[i]
        j = seen.get(target - value, -1)
        if j >= 0:
            matches += 1
            checksum = (checksum * 31 + j) % modulus
            checksum = (checksum * 31 + i) % modulus
        seen[value] = i
    checksum = (checksum * 31 + matches) % modulus
    print(f"two_sum_hash n={n} matches={matches} checksum={checksum}")


main()
