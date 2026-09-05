# WZAUDIT: bench string_build twin (Python). Same LCG pieces, join, split, int parse, same
# checksum line as main.wzi.


def next_state(state):
    return (state * 48271) % 2147483647


def main():
    n = 1_000_000
    modulus = 1_000_000_007
    parts = []
    state = 12345
    for _ in range(n):
        state = next_state(state)
        v = state % 1_000_000
        parts.append(f"{v}")
    joined = ",".join(parts)
    pieces = joined.split(",")
    checksum = 0
    for p in pieces:
        checksum = (checksum * 31 + int(p)) % modulus
    print(f"string_build len={len(joined)} pieces={len(pieces)} checksum={checksum}")


main()
