<!-- WZAUDIT: machine-written bench summary. Do not edit; rerun the bench. -->

# Concurrency bench 2026-09-05-003907

- wzi: `wzi 0.0.1`
- scheduler: one green thread at a time, so overhead, not speedup, is measured

| Probe | Outcome | seq ms | conc ms | overhead | other ms | process s |
| --- | --- | --- | --- | --- | --- | --- |
| `conc_chunked_sum.wzi` | ok | 152 | 170 | 1.12 |  | 0.985 |
| `conc_chunked_sum_deterministic.wzi` | ok | 120 | 132 | 1.1 | channels_ms=158 | 1.069 |
| `conc_merge_sort.wzi` | ok | 4723 | 4701 | 1.0 |  | 9.911 |
| `conc_nqueens.wzi` | ok | 418 | 448 | 1.07 |  | 0.881 |
| `conc_pipeline_running_max.wzi` | ok | 146 | 296 | 2.03 | rendezvous_ms=511 | 1.074 |
| `conc_word_count.wzi` | ok | 190 | 171 | 0.9 |  | 0.539 |
