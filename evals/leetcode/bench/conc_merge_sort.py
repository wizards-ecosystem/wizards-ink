# WZAUDIT: Python reference for probes/conc_merge_sort.wzi. Threads, because a worker
# process cannot cleanly open a nested pool; the GIL serializes them, so no speedup.
import time
from concurrent.futures import ThreadPoolExecutor


def build(n):
    xs, seed = [], 3
    for _ in range(n):
        seed = (seed * 1103515245 + 12345) % 2147483648
        xs.append(seed % 100000 - 50000)
    return xs


def merge(a, b):
    out, i, j = [], 0, 0
    while i < len(a) and j < len(b):
        if a[i] <= b[j]:
            out.append(a[i])
            i += 1
        else:
            out.append(b[j])
            j += 1
    out.extend(a[i:])
    out.extend(b[j:])
    return out


def seq_sort(xs):
    if len(xs) <= 1:
        return xs
    mid = len(xs) // 2
    return merge(seq_sort(xs[:mid]), seq_sort(xs[mid:]))


def par_sort(xs, cutoff):
    if len(xs) <= cutoff:
        return seq_sort(xs)
    mid = len(xs) // 2
    with ThreadPoolExecutor(max_workers=2) as pool:
        left = pool.submit(par_sort, xs[:mid], cutoff)
        right = pool.submit(par_sort, xs[mid:], cutoff)
        return merge(left.result(), right.result())


if __name__ == "__main__":
    xs = build(200_000)
    t0 = time.perf_counter()
    a = seq_sort(xs)
    t1 = time.perf_counter()
    b = par_sort(xs, 4096)
    t2 = time.perf_counter()
    print(f"bench merge_sort seq_ms={int((t1 - t0) * 1000)} conc_ms={int((t2 - t1) * 1000)} same={str(a == b).lower()} n=200000 cutoff=4096")
