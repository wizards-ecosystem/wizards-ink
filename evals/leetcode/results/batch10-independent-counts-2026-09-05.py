"""WZAUDIT: independent finite-domain and boundary arithmetic checks; no Wizzy execution."""
import itertools
import json
import math


counts = {
    "lc5_binary_strings": sum(2**length for length in range(1, 9)),
    "lc17_digit_strings": sum(8**length for length in range(1, 4)),
    "lc39_candidate_target_pairs": (2**4 - 1) * 12,
    "lc40_ternary_target_pairs": sum(3**length for length in range(1, 6)) * 8,
    "lc43_numeric_pairs": 100 * 100,
    "lc46_distinct_ordered_inputs": sum(math.perm(4, length) for length in range(1, 5)),
    "lc91_digit_strings": sum(5**length for length in range(1, 6)),
    "lc97_binary_triples": (1 + 2 + 4) ** 2 * (1 + 2 + 4 + 8 + 16),
    "lc139_dictionary_string_pairs": (2**6 - 1) * sum(2**length for length in range(1, 6)),
    "lc152_signed_arrays": sum(5**length for length in range(1, 6)),
}
assert list(counts.values()) == [510, 584, 180, 2904, 10000, 64, 3905, 1519, 3906, 3905]

sums = [
    values
    for length in range(1, 4)
    for values in itertools.combinations_with_replacement(range(11, 41), length)
    if sum(values) == 40
]
assert len(sums) == 19
assert sums == [
    (40,),
    (11, 29), (12, 28), (13, 27), (14, 26), (15, 25),
    (16, 24), (17, 23), (18, 22), (19, 21), (20, 20),
    (11, 11, 18), (11, 12, 17), (11, 13, 16), (11, 14, 15),
    (12, 12, 16), (12, 13, 15), (12, 14, 14), (13, 13, 14),
]
assert len([twos for twos in range(51) if 0 <= 30 - 2 * twos <= 50]) == 16
assert len(list(itertools.product("pqrs", repeat=4))) == 256
assert len(list(itertools.permutations([-10, 10, -9, 9, 0, 1]))) == 720

nines = 10**200 - 1
assert str(nines * nines) == "9" * 199 + "8" + "0" * 199 + "1"
assert str(nines * 9) == "8" + "9" * 199 + "1"
assert str(10**199 * 10**199) == "1" + "0" * 398
assert str(5 * 10**199 * 2) == "1" + "0" * 200

def single_or_pair_tilings(length):
    return sum(math.comb(length - pairs, pairs) for pairs in range(length // 2 + 1))


assert single_or_pair_tilings(45) == 1836311903
assert single_or_pair_tilings(44) == 1134903170
assert single_or_pair_tilings(98) > 2**63 - 1

words = {
    "z" * 17 + "".join(letters)
    for letters in itertools.islice(itertools.product("abcdefghijklmnopqrstuvwxyz", repeat=3), 999)
}
words.add("a" * 20)
assert len(words) == 1000 and all(len(word) == 20 for word in words)
assert "z" * 17 + "aaa" in words and "z" * 20 not in words

core = [-2] + [2] * 30
products = [math.prod(core[start:end]) for start in range(len(core)) for end in range(start + 1, len(core) + 1)]
assert min(products) == -(2**31) and max(products) == 2**30
assert all(-(2**31) <= value < 2**31 for value in products)
assert len(core + [0] * 19969) == 20000

print(json.dumps({"finite_domains": counts, "boundary_checks": "passed"}, sort_keys=True))
