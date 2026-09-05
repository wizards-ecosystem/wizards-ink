# WZAUDIT: bench lcs_dp twin (Python). Same LCG strings, full 2-D table, same checksum line as main.wzi.


def next_state(state):
    return (state * 48271) % 2147483647


def main():
    m = 3000
    n = 3000
    modulus = 1_000_000_007
    state = 12345
    pieces = []
    for _ in range(m):
        state = next_state(state)
        pieces.append(chr(97 + state % 4))
    a = "".join(pieces)
    pieces = []
    for _ in range(n):
        state = next_state(state)
        pieces.append(chr(97 + state % 4))
    b = "".join(pieces)
    ac = [ord(c) for c in a]
    bc = [ord(c) for c in b]
    dp = [[0] * (n + 1) for _ in range(m + 1)]
    for i in range(1, m + 1):
        for j in range(1, n + 1):
            if ac[i - 1] == bc[j - 1]:
                dp[i][j] = dp[i - 1][j - 1] + 1
            else:
                dp[i][j] = max(dp[i - 1][j], dp[i][j - 1])
    checksum = 0
    for i in range(m + 1):
        checksum = (checksum * 31 + dp[i][n]) % modulus
    print(f"lcs_dp lcs={dp[m][n]} checksum={checksum}")


main()
