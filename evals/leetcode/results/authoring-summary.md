<!-- WZAUDIT: machine-written authoring summary. Rerun build_manifest.py to refresh. -->

# Authoring summary

- problems: 20
- status: pass 20
- verify cycles: mean 1.6, max 4, first-try clean 14/20
- test blocks: 97
- friction by author classification: author_error_fixed 6, bug 1, gap 6, limitation 4
- known findings hit: WZA-001 x1, WZA-002 x3

## Missing prelude surface, by how many problems reached for it

- `enumerate`: 4
- `reverse`: 2
- `reversed range iteration (the suffix-maximum scan is written as `for k in 0..n { let i = n - 1 - k }`; already listed in AUTHORING.md, cost no verify cycle)`: 1
- `Map entry access that mutates a stored value in place (m[k].push(v) or Map.get_or_insert), so a Map<K, List<V>> can append without the copy-back idiom`: 1
- `sum on List<Int> (the large test tallies group sizes with a var and +=)`: 1
- `chr-style shorthand: character() answers Option<String> and needs .unwrap() when building letters from code points`: 1
- `all`: 1
- `last`: 1
- `flatten on Option<Option<T>> (items.get(at) on a List<Int?> answers Option<Option<Int>>, and ?? only peels one layer, so node_at needs a match on Some(Some(v)))`: 1
- `and_then on Option (same place; ?. cannot help because there is no member to chain)`: 1
- `a way to push an Option's payload into a List without a match (extend, or iterating an Option), which is the only reason push_present exists`: 1
- `remove(i) on List`: 1
- `reverse (List)`: 1
- `reversed ranges (a way to iterate a range or list back to front)`: 1
- `fold (List)`: 1
- `Map.get_or_insert (Python's setdefault; the missing-child branch became a separate inout fn add_child reached through `?? trie.add_child(node, c)`)`: 1
- `reversed ranges (a rev() on Range or a descending range spelling)`: 1
- `sum`: 1
- `fold`: 1

## Per problem

| File | Status | Cycles | Tests | VM s | LOC wzi/py | vs py | vs rs | vs go | Friction | Findings |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `lc0001_two_sum.wzi` | pass | 2 | 5 | 0.18 | 12/8 |  |  |  | 2 |  |
| `lc0003_longest_substring_without_repeating_characters.wzi` | pass | 3 | 4 | 0.21 | 16/9 |  |  |  | 2 |  |
| `lc0015_three_sum.wzi` | pass | 2 | 5 | 2.959 | 34/21 |  |  |  | 0 |  |
| `lc0023_merge_k_sorted_lists.wzi` | pass | 1 | 5 | 0.377 | 55/28 |  |  |  | 2 |  |
| `lc0033_search_in_rotated_sorted_array.wzi` | pass | 1 | 5 | 0.227 | 25/17 |  |  |  | 0 |  |
| `lc0042_trapping_rain_water.wzi` | pass | 1 | 5 | 0.167 | 19/13 |  |  |  | 0 |  |
| `lc0049_group_anagrams.wzi` | pass | 1 | 4 | 0.47 | 22/12 |  |  |  | 0 |  |
| `lc0051_n_queens.wzi` | pass | 1 | 5 | 1.98 | 51/19 |  |  |  | 0 |  |
| `lc0076_minimum_window_substring.wzi` | pass | 3 | 4 | 1.4 | 41/20 |  |  |  | 2 |  |
| `lc0102_binary_tree_level_order_traversal.wzi` | pass | 4 | 6 | 0.461 | 47/31 |  |  |  | 2 | WZA-002 |
| `lc0104_maximum_depth_of_binary_tree.wzi` | pass | 1 | 6 | 0.251 | 94/55 |  |  |  | 2 | WZA-001, WZA-002 |
| `lc0121_best_time_to_buy_and_sell_stock.wzi` | pass | 1 | 5 | 0.528 | 9/7 |  |  |  | 0 |  |
| `lc0146_lru_cache.wzi` | pass | 1 | 5 | 1.155 | 57/40 |  |  |  | 1 |  |
| `lc0206_reverse_linked_list.wzi` | pass | 4 | 5 | 0.89 | 62/26 |  |  |  | 3 | WZA-002 |
| `lc0207_course_schedule.wzi` | pass | 1 | 5 | 0.8 | 26/16 |  |  |  | 0 |  |
| `lc0208_implement_trie_prefix_tree.wzi` | pass | 1 | 4 | 1.283 | 39/27 |  |  |  | 0 |  |
| `lc0217_contains_duplicate.wzi` | pass | 1 | 5 | 0.714 | 10/7 |  |  |  | 0 |  |
| `lc0238_product_of_array_except_self.wzi` | pass | 1 | 4 | 0.289 | 16/12 |  |  |  | 1 |  |
| `lc0875_koko_eating_bananas.wzi` | pass | 1 | 5 | 0.33 | 23/11 |  |  |  | 0 |  |
| `lc0973_k_closest_points_to_origin.wzi` | pass | 1 | 5 | 0.45 | 20/9 |  |  |  | 0 |  |
