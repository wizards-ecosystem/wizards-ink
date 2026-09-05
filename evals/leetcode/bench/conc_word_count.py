# WZAUDIT: Python reference for probes/conc_word_count.wzi. ProcessPoolExecutor over 8
# slices, Counter merge after the pool joins.
import time
from collections import Counter
from concurrent.futures import ProcessPoolExecutor

VOCAB = ["the", "quick", "brown", "fox", "jumps", "over", "lazy", "dog", "wizzy", "scope"]


def build_words(n):
    words, seed = [], 11
    for _ in range(n):
        seed = (seed * 1103515245 + 12345) % 2147483648
        words.append(VOCAB[seed % len(VOCAB)])
    return words


def count_range(job):
    words, lo, hi = job
    counts = Counter()
    for i in range(lo, hi):
        counts[words[i]] += 1
    return counts


def seq_count(words):
    return count_range((words, 0, len(words)))


def par_count(words, parts):
    n = len(words)
    jobs = [(words, n * p // parts, n * (p + 1) // parts) for p in range(parts)]
    merged = Counter()
    with ProcessPoolExecutor(max_workers=parts) as pool:
        for counts in pool.map(count_range, jobs):
            merged.update(counts)
    return merged


if __name__ == "__main__":
    words = build_words(200_000)
    t0 = time.perf_counter()
    a = seq_count(words)
    t1 = time.perf_counter()
    b = par_count(words, 8)
    t2 = time.perf_counter()
    print(f"bench word_count seq_ms={int((t1 - t0) * 1000)} conc_ms={int((t2 - t1) * 1000)} same={str(a == b).lower()} n=200000 tasks=8")
