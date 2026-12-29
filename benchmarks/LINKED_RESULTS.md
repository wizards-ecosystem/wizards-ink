# Linked native results

Workloads at `5929066b1a58f73c01eee890dd0a4d4e55e697e1`, 2026-12-29 10:48 UTC.
Timing was measured on Intel(R) Core(TM) i7-10510U CPU @ 1.80GHz (Linux-6.12.121+deb13-amd64-x86_64-with-glibc2.41), CPU 0.
Record SHA-256 `6bdad0743368add752d3bc310568d285e9373dc8cbdf6536649eca06c4c3c1e3`.

- Candidate compiler `wzi 0.3.0`, SHA-256 `d8bb056f6a290dadace8c25bb0240e846ed8f9a69cc63c00b81be4591c42b975`.

Each of 2 groups used 2 warmups and 7 timed launches per workload. Times include process launch. Each executable had to print the expected output on every launch.

Times are medians and ranges in ms. The coefficient of variation is the population standard deviation divided by the mean across timed launches. See the [method](README.md).

| Workload | Candidate ms | Coefficient of variation |
| --- | ---: | ---: |
| are-we-fast-yet/bounce | 2.240 (2.231 to 2.426) | 2.1% |
| are-we-fast-yet/cd | 5.625 (4.782 to 5.820) | 4.8% |
| are-we-fast-yet/json | 28.128 (27.544 to 30.900) | 3.0% |
| are-we-fast-yet/list | 6.193 (5.314 to 6.567) | 7.7% |
| are-we-fast-yet/mandelbrot | 2.008 (1.999 to 2.092) | 1.3% |
| are-we-fast-yet/nbody | 2.063 (2.050 to 2.121) | 1.0% |
| are-we-fast-yet/permute | 2.474 (2.457 to 2.550) | 1.0% |
| are-we-fast-yet/queens | 2.340 (2.329 to 2.406) | 0.9% |
| are-we-fast-yet/sieve | 2.239 (2.193 to 2.747) | 7.8% |
| are-we-fast-yet/soak/havlak | 522.674 (517.165 to 584.912) | 3.7% |
| are-we-fast-yet/storage | 4.519 (4.222 to 4.620) | 2.9% |
| are-we-fast-yet/towers | 4.334 (4.297 to 4.506) | 1.2% |
| memory/alloc_churn | 34.816 (34.682 to 43.169) | 6.1% |
| memory/cow_shared | 4.027 (3.905 to 4.512) | 4.0% |
| memory/cow_unique | 6.361 (5.544 to 6.644) | 6.4% |
| memory/deep_drop | 86.140 (85.531 to 87.426) | 0.5% |
| memory/frame_reuse | 31.951 (31.297 to 33.997) | 2.1% |
| memory/green_fanout | 2439.920 (2415.538 to 2492.321) | 1.0% |
| memory/list_map_churn | 26.300 (23.305 to 45.989) | 25.7% |
