# WZAUDIT: Python reference for probes/conc_nqueens.wzi. ProcessPoolExecutor, one job per
# first-row column.
import time
from concurrent.futures import ProcessPoolExecutor


def place(n, cols, d1, d2):
    full = (1 << n) - 1
    if cols == full:
        return 1
    count = 0
    free = full & ~(cols | d1 | d2)
    while free:
        bit = free & -free
        free -= bit
        count += place(n, cols | bit, ((d1 | bit) << 1) & full, (d2 | bit) >> 1)
    return count


def seq_queens(n):
    return place(n, 0, 0, 0)


def from_column(job):
    n, col = job
    bit = 1 << col
    full = (1 << n) - 1
    return place(n, bit, (bit << 1) & full, bit >> 1)


def par_queens(n):
    with ProcessPoolExecutor(max_workers=n) as pool:
        return sum(pool.map(from_column, [(n, col) for col in range(n)]))


if __name__ == "__main__":
    t0 = time.perf_counter()
    a = seq_queens(11)
    t1 = time.perf_counter()
    b = par_queens(11)
    t2 = time.perf_counter()
    print(f"bench nqueens seq_ms={int((t1 - t0) * 1000)} conc_ms={int((t2 - t1) * 1000)} same={str(a == b and a == 2680).lower()} n=11 tasks=11")
