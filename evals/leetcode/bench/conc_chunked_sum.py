# WZAUDIT: Python reference for probes/conc_chunked_sum.wzi. ProcessPoolExecutor fan-out;
# each job pickles the whole list into a worker process, which is the honest CPython cost.
import time
from concurrent.futures import ProcessPoolExecutor


def build(n):
    xs, seed = [], 7
    for _ in range(n):
        seed = (seed * 1103515245 + 12345) % 2147483648
        xs.append(seed % 1000)
    return xs


def seq_sum(xs):
    total = 0
    for x in xs:
        total += x
    return total


def chunk_sum(job):
    xs, lo, hi = job
    total = 0
    for i in range(lo, hi):
        total += xs[i]
    return total


def par_sum(xs, parts):
    n = len(xs)
    jobs = [(xs, n * p // parts, n * (p + 1) // parts) for p in range(parts)]
    with ProcessPoolExecutor(max_workers=parts) as pool:
        return sum(pool.map(chunk_sum, jobs))


if __name__ == "__main__":
    xs = build(1_000_000)
    t0 = time.perf_counter()
    a = seq_sum(xs)
    t1 = time.perf_counter()
    b = par_sum(xs, 8)
    t2 = time.perf_counter()
    print(f"bench chunked_sum seq_ms={int((t1 - t0) * 1000)} conc_ms={int((t2 - t1) * 1000)} same={str(a == b).lower()} n=1000000 tasks=8")
