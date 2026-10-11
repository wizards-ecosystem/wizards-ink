"""WZAUDIT: counted scalar text and independent original-domain relations."""

from collections import Counter, deque
from functools import lru_cache
from fractions import Fraction
from itertools import combinations, product
import re

from comparison_inputs import integer, materialize, strict

IDS = (3, 5, 17, 20, 22, 43, 49, 72, 76, 91, 97, 125, 139, 150, 424, 567, 1143)
REQUIRED_HELPERS = {20: {"closer_of"}, 22: {"place"}, 49: {"letter_counts"},
                    76: {"admit", "release"}, 150: {"op_of", "apply"},
                    424: {"slot"}, 567: {"letter", "shift"}}
SCALAR_OUTPUT = {3, 20, 72, 91, 97, 125, 139, 150, 424, 567, 1143}
BOOL_OUTPUT = {20, 97, 125, 139, 567}
LETTERS = "abcdefghijklmnopqrstuvwxyz"
PHONE = {str(i + 2): letters for i, letters in enumerate(
    ("abc", "def", "ghi", "jkl", "mno", "pqrs", "tuv", "wxyz"))}
NATIVE_EXAMPLES = {
    3: (0, ["abcabcbb"]), 5: (0, ["babad"]), 17: (0, ["23"]),
    20: (0, ["()[]{}"]), 22: (3, []), 43: (0, ["123", "456"]),
    49: (0, ["eat", "tea", "tan", "ate", "nat", "bat"]),
    72: (0, ["horse", "ros"]), 76: (0, ["ADOBECODEBANC", "ABC"]),
    91: (0, ["226"]), 97: (0, ["aabcc", "dbbca", "aadbbcbcac"]),
    125: (0, ["A man, a plan, a canal: Panama"]),
    139: (0, ["leetcode", "leet", "code"]),
    150: (0, ["2", "1", "+", "3", "*"]), 424: (1, ["AABABBA"]),
    567: (0, ["ab", "eidbaooo"]), 1143: (0, ["abcde", "ace"])
}


def scalar(value):
    integer(value, "scalar")
    if not 0 <= value <= 0x10FFFF or 0xD800 <= value <= 0xDFFF:
        raise ValueError("invalid Unicode scalar")
    return chr(value)


def read_strings(numbers, at=0):
    if at >= len(numbers):
        raise ValueError("missing string count")
    count = integer(numbers[at], "string count")
    at += 1
    if count < 0 or count > len(numbers) - at:
        raise ValueError("invalid string count")
    strings = []
    for _ in range(count):
        if at >= len(numbers):
            raise ValueError("missing scalar count")
        length = integer(numbers[at], "scalar count")
        at += 1
        if length < 0 or length > len(numbers) - at:
            raise ValueError("invalid scalar count")
        strings.append("".join(scalar(value) for value in numbers[at:at + length]))
        at += length
    return strings, at


def decode_input(numbers):
    if not isinstance(numbers, list) or any(type(value) is not int for value in numbers):
        raise ValueError("text payload must contain strict integers")
    strings, at = read_strings(numbers)
    if at != len(numbers):
        raise ValueError("trailing input values")
    return strings


def encode_strings(strings):
    return [len(strings), *[value for text in strings for value in (len(text), *map(ord, text))]]


def ascii_domain(text, alphabet, low, high):
    if not low <= len(text) <= high or any(char not in alphabet for char in text):
        raise ValueError("text outside original length/alphabet")


def decimal_operand(token):
    if not re.fullmatch(r"[+-]?[0-9]+", token):
        raise ValueError("RPN operand is not decimal integer text")
    negative = token.startswith("-")
    digits = token[1:] if token[0] in "+-" else token
    value = 0
    for char in digits:
        value = value * 10 + ord(char) - 48
        if value > 200:
            raise ValueError("RPN operand outside original domain")
    return -value if negative else value


def rpn_value(tokens):
    stack = []
    for token in tokens:
        if token in ("+", "-", "*", "/"):
            if len(stack) < 2:
                raise ValueError("RPN missing operand")
            b, a = stack.pop(), stack.pop()
            if token == "+":
                value = a + b
            elif token == "-":
                value = a - b
            elif token == "*":
                value = a * b
            else:
                if not b:
                    raise ValueError("RPN zero divisor")
                value = abs(a) // abs(b) * (-1 if (a < 0) != (b < 0) else 1)
            if not -(2**31) <= value < 2**31:
                raise ValueError("RPN intermediate outside signed32")
            stack.append(value)
        else:
            stack.append(decimal_operand(token))
    if len(stack) != 1:
        raise ValueError("RPN expression is not one complete tree")
    return stack[0]


def decode_count(text):
    counts = [1] + [0] * len(text)
    for end in range(1, len(text) + 1):
        if text[end - 1] != "0":
            counts[end] += counts[end - 1]
        if end >= 2 and text[end - 2] != "0" and int(text[end - 2:end]) <= 26:
            counts[end] += counts[end - 2]
    return counts[-1]


def expression_tree_value(tokens):
    forest = []
    for token in tokens:
        if token in ("+", "-", "*", "/"):
            if len(forest) < 2:
                raise ValueError("expression tree missing child")
            right, left = forest.pop(), forest.pop()
            forest.append((token, left, right))
        else:
            forest.append(decimal_operand(token))
    if len(forest) != 1:
        raise ValueError("expression tree has multiple roots")
    pending = [(forest[0], False)]
    values = []
    while pending:
        node, visited = pending.pop()
        if isinstance(node, int):
            values.append(node)
        elif visited:
            right, left = values.pop(), values.pop()
            op = node[0]
            values.append(left + right if op == "+" else left - right if op == "-" else
                          left * right if op == "*" else int(Fraction(left, right)))
        else:
            pending.extend(((node, True), (node[2], False), (node[1], False)))
    return values[0]


@lru_cache(maxsize=32768)
def decodings_by_cuts(text):
    codebook = tuple(map(str, range(1, 27)))
    answer = 0
    for cuts in range(1 << (len(text) - 1)):
        start = 0
        valid = True
        for end in range(1, len(text) + 1):
            if end == len(text) or cuts & (1 << (end - 1)):
                if text[start:end] not in codebook:
                    valid = False
                    break
                start = end
        answer += valid
    return answer


@lru_cache(maxsize=2048)
def edit_graph_distance(first, second):
    alphabet = set(first + second)
    bound = max(len(first), len(second))
    queue = deque([(first, 0)])
    seen = {first}
    while queue:
        text, depth = queue.popleft()
        if text == second:
            return depth
        neighbors = {text[:at] + text[at + 1:] for at in range(len(text))}
        neighbors.update(text[:at] + char + text[at + 1:] for at in range(len(text)) for char in alphabet)
        if len(text) < bound:
            neighbors.update(text[:at] + char + text[at:] for at in range(len(text) + 1) for char in alphabet)
        for following in neighbors - seen:
            seen.add(following)
            queue.append((following, depth + 1))
    raise ValueError("bounded edit graph unexpectedly disconnected")


def minimum_windows(source, target):
    need = Counter(target)
    if len(source) <= 8:
        admitted = [source[start:end] for start in range(len(source))
                    for end in range(start + 1, len(source) + 1)
                    if not need - Counter(source[start:end])]
        if not admitted:
            return {""}
        length = min(map(len, admitted))
        return {text for text in admitted if len(text) == length}
    have = Counter()
    missing = len(target)
    start = 0
    best_length = len(source) + 1
    answers = set()
    for end, char in enumerate(source):
        if have[char] < need[char]:
            missing -= 1
        have[char] += 1
        while missing == 0:
            length = end - start + 1
            if length < best_length:
                best_length = length
                answers = {source[start:end + 1]}
            elif length == best_length:
                answers.add(source[start:end + 1])
            removed = source[start]
            have[removed] -= 1
            if have[removed] < need[removed]:
                missing += 1
            start += 1
    return answers or {""}


def validate_input(problem, numbers, parameter, original=True):
    if type(problem) is not int or problem not in IDS:
        raise ValueError("unknown text problem")
    integer(parameter, "parameter")
    strings = decode_input(numbers)
    if problem not in (22, 424) and parameter != 0:
        raise ValueError("unused parameter must be zero")
    wanted = {3: 1, 5: 1, 17: 1, 20: 1, 22: 0, 43: 2, 72: 2, 76: 2,
              91: 1, 97: 3, 125: 1, 424: 1, 567: 2, 1143: 2}.get(problem)
    if wanted is not None and len(strings) != wanted:
        raise ValueError("wrong input string cardinality")
    if problem == 3:
        if len(strings[0]) > 100000:
            raise ValueError("LC3 exceeds scalar length100000")
    elif problem == 5:
        ascii_domain(strings[0], LETTERS + LETTERS.upper() + "0123456789", 1, 1000)
    elif problem == 17:
        ascii_domain(strings[0], "23456789", 1 if original else 0, 4)
    elif problem == 20:
        ascii_domain(strings[0], "()[]{}", 1, 10000)
    elif problem == 22:
        if not 1 <= parameter <= 8:
            raise ValueError("LC22 n outside1..8")
    elif problem == 43:
        for text in strings:
            ascii_domain(text, "0123456789", 1, 200)
            if len(text) > 1 and text[0] == "0":
                raise ValueError("LC43 leading zero")
    elif problem == 49:
        if not 1 <= len(strings) <= 10000:
            raise ValueError("LC49 word count outside1..10000")
        for text in strings:
            ascii_domain(text, LETTERS, 0, 100)
    elif problem == 72:
        for text in strings:
            ascii_domain(text, LETTERS, 0, 500)
    elif problem == 76:
        for text in strings:
            ascii_domain(text, LETTERS + LETTERS.upper(), 1, 100000)
        if original and len(minimum_windows(*strings)) != 1:
            raise ValueError("LC76 primary answer content is not unique")
    elif problem == 91:
        ascii_domain(strings[0], "0123456789", 1, 100)
        if decode_count(strings[0]) >= 2**31:
            raise ValueError("LC91 final count outside signed32")
    elif problem == 97:
        for text, high in zip(strings, (100, 100, 200)):
            ascii_domain(text, LETTERS, 0, high)
    elif problem == 125:
        ascii_domain(strings[0], "".join(map(chr, range(32, 127))), 1, 200000)
    elif problem == 139:
        if not 2 <= len(strings) <= 1001 or len(set(strings[1:])) != len(strings) - 1:
            raise ValueError("LC139 dictionary cardinality/uniqueness")
        ascii_domain(strings[0], LETTERS, 1, 300)
        for text in strings[1:]:
            ascii_domain(text, LETTERS, 1, 20)
    elif problem == 150:
        if not 1 <= len(strings) <= 10000:
            raise ValueError("LC150 token count")
        rpn_value(strings)
    elif problem == 424:
        ascii_domain(strings[0], LETTERS.upper(), 1, 100000)
        if not 0 <= parameter <= len(strings[0]):
            raise ValueError("LC424 budget")
    elif problem == 567:
        for text in strings:
            ascii_domain(text, LETTERS, 1, 10000)
    elif problem == 1143:
        for text in strings:
            ascii_domain(text, LETTERS, 1, 1000)


@lru_cache(maxsize=9)
def parentheses(n):
    if n == 0:
        return frozenset([""])
    return frozenset("(" + left + ")" + right for split in range(n)
                     for left in parentheses(split) for right in parentheses(n - 1 - split))


def expected(problem, strings, parameter):
    text = strings[0] if strings else ""
    if problem == 3:
        if len(text) <= 8:
            return max((end - start for start in range(len(text) + 1)
                        for end in range(start, len(text) + 1)
                        if len(set(text[start:end])) == end - start), default=0)
        current = set()
        left = best = 0
        for right, char in enumerate(text):
            while char in current:
                current.remove(text[left])
                left += 1
            current.add(char)
            best = max(best, right - left + 1)
        return best
    if problem == 5:
        if len(text) <= 8:
            return max(end - start for start in range(len(text))
                       for end in range(start + 1, len(text) + 1)
                       if text[start:end] == text[start:end][::-1])
        table = [[False] * len(text) for _ in text]
        best = 0
        for length in range(1, len(text) + 1):
            for start in range(len(text) - length + 1):
                end = start + length - 1
                table[start][end] = text[start] == text[end] and (length <= 2 or table[start + 1][end - 1])
                if table[start][end]:
                    best = length
        return best
    if problem == 17:
        return {"".join(chars) for chars in product(*(PHONE[digit] for digit in text))}
    if problem == 20:
        while True:
            reduced = text.replace("()", "").replace("[]", "").replace("{}", "")
            if reduced == text:
                return not text
            text = reduced
    if problem == 22:
        return parentheses(parameter)
    if problem == 43:
        return str(int(strings[0]) * int(strings[1]))
    if problem == 49:
        return Counter(("".join(sorted(word)), word) for word in strings)
    if problem in (72, 1143):
        a, b = strings
        table = [[0] * (len(b) + 1) for _ in range(len(a) + 1)]
        if problem == 72:
            table[0] = list(range(len(b) + 1))
            for index in range(len(a) + 1):
                table[index][0] = index
        for i, left in enumerate(a, 1):
            for j, right in enumerate(b, 1):
                if problem == 72:
                    table[i][j] = min(table[i - 1][j] + 1, table[i][j - 1] + 1,
                                      table[i - 1][j - 1] + (left != right))
                else:
                    table[i][j] = table[i - 1][j - 1] + 1 if left == right else max(table[i - 1][j], table[i][j - 1])
        answer = table[-1][-1]
        if problem == 72 and max(len(a), len(b)) <= 4:
            graph_answer = edit_graph_distance(a, b)
            if graph_answer != answer:
                raise ValueError("edit graph and table oracles disagree")
        if problem == 1143 and max(len(a), len(b)) <= 5:
            subsets = [{"".join(char for bit, char in enumerate(text) if mask & (1 << bit))
                        for mask in range(1 << len(text))} for text in (a, b)]
            if max(map(len, subsets[0] & subsets[1])) != answer:
                raise ValueError("subsequence enumeration and table oracles disagree")
        return answer
    if problem == 76:
        return minimum_windows(*strings)
    if problem == 91:
        answer = decode_count(text)
        if len(text) <= 6 and decodings_by_cuts(text) != answer:
            raise ValueError("codebook cuts and decoding DAG oracles disagree")
        return answer
    if problem == 97:
        a, b, target = strings
        if len(a) + len(b) != len(target):
            return False
        if max(len(a), len(b)) <= 3:
            for owned in combinations(range(len(target)), len(a)):
                positions = set(owned)
                if "".join(target[index] for index in owned) == a and "".join(char for index, char in enumerate(target) if index not in positions) == b:
                    return True
            return False
        reachable = {(0, 0)}
        for k, char in enumerate(target):
            following = set()
            for i, j in reachable:
                if i < len(a) and a[i] == char:
                    following.add((i + 1, j))
                if j < len(b) and b[j] == char:
                    following.add((i, j + 1))
            reachable = following
        return (len(a), len(b)) in reachable
    if problem == 125:
        normalized = "".join(char.lower() for char in text if char in LETTERS + LETTERS.upper() + "0123456789")
        return normalized == normalized[::-1]
    if problem == 139:
        if len(text) <= 5:
            for cuts in range(1 << (len(text) - 1)):
                starts = [0] + [index + 1 for index in range(len(text) - 1) if cuts & (1 << index)] + [len(text)]
                if all(text[start:end] in strings[1:] for start, end in zip(starts, starts[1:])):
                    return True
            return False
        dictionary = set(strings[1:])
        reachable = {0}
        for end in range(1, len(text) + 1):
            if any(text[start:end] in dictionary for start in tuple(reachable)):
                reachable.add(end)
        return len(text) in reachable
    if problem == 150:
        return expression_tree_value(strings)
    if problem == 424:
        if len(text) <= 8:
            return max((end - start for start in range(len(text))
                        for end in range(start + 1, len(text) + 1)
                        if end - start - max(Counter(text[start:end]).values()) <= parameter), default=0)
        best = 0
        for desired in set(text):
            left = used = 0
            for right, char in enumerate(text):
                used += char != desired
                while used > parameter:
                    used -= text[left] != desired
                    left += 1
                best = max(best, right - left + 1)
        return best
    if problem == 567:
        pattern, source = strings
        if len(pattern) > len(source):
            return False
        if len(source) <= 5:
            return any(sorted(source[start:start + len(pattern)]) == sorted(pattern)
                       for start in range(len(source) - len(pattern) + 1))
        want = Counter(pattern)
        found = Counter(source[:len(pattern)])
        if found == want:
            return True
        for end in range(len(pattern), len(source)):
            removed = source[end - len(pattern)]
            found[removed] -= 1
            if not found[removed]:
                del found[removed]
            found[source[end]] += 1
            if found == want:
                return True
        return False
    raise ValueError("unknown text oracle")


def validate_output(problem, numbers, parameter, output, *, original=True, analytic=None):
    if analytic is not None:
        raise ValueError("text oracle does not accept opaque analytic answers")
    if not isinstance(output, list) or any(type(value) is not int for value in output):
        raise ValueError("text output must be strict integers")
    strings = decode_input(numbers)
    want = expected(problem, strings, parameter)
    if problem in SCALAR_OUTPUT:
        if output != [int(want)]:
            raise ValueError("wrong scalar/Boolean text answer")
        return
    if problem in (5, 43, 76):
        decoded, at = read_strings([1, *output])
        if at != len(output) + 1:
            raise ValueError("trailing string answer values")
        answer = decoded[0]
        if problem == 5:
            valid = len(answer) == want and answer == answer[::-1] and answer in strings[0]
        elif problem == 76:
            valid = answer in want
        else:
            valid = answer == want
        if not valid:
            raise ValueError("wrong complete string answer")
        return
    if problem in (17, 22):
        answers, at = read_strings(output)
        if at != len(output) or len(answers) != len(set(answers)) or set(answers) != want:
            raise ValueError("wrong complete string-set answer")
        return
    if not output:
        raise ValueError("missing group count")
    count = integer(output[0], "group count")
    if not 1 <= count <= len(strings):
        raise ValueError("invalid group count")
    at = 1
    actual = Counter()
    signatures = set()
    for _ in range(count):
        group, at = read_strings(output, at)
        if not group:
            raise ValueError("empty anagram group")
        signature = "".join(sorted(group[0]))
        if signature in signatures or any("".join(sorted(word)) != signature for word in group):
            raise ValueError("split or mixed anagram signature")
        signatures.add(signature)
        actual.update((signature, word) for word in group)
    if at != len(output) or actual != want:
        raise ValueError("wrong complete anagram occurrence partition")


def words(alphabet, low, high):
    return ["".join(chars) for length in range(low, high + 1) for chars in product(alphabet, repeat=length)]


def small_inputs(problem):
    if problem == 3:
        for text in words("ab +\u20ac\U0001f642", 0, 5):
            yield [text], 0, "extension" if "\U0001f642" in text else "original"
    elif problem in (5, 20, 91, 125):
        alphabet, high = {5: ("ab", 8), 20: ("()[]{}", 5), 91: ("01267", 6), 125: ("aA0 ,", 5)}[problem]
        for text in words(alphabet, 1, high):
            yield [text], 0, "original"
    elif problem == 17:
        for text in words("23456789", 1, 4):
            yield [text], 0, "original"
    elif problem == 22:
        for n in range(1, 9):
            yield [], n, "original"
    elif problem == 43:
        for a, b in product(range(100), repeat=2):
            yield [str(a), str(b)], 0, "original"
    elif problem == 49:
        for count in range(1, 5):
            for group in product(("", "a", "b", "ab", "ba", "aa"), repeat=count):
                yield list(group), 0, "original"
    elif problem in (72, 76, 567, 1143):
        maximum = 4 if problem == 72 else 5
        for a, b in product(words("ab", 0 if problem == 72 else 1, maximum), repeat=2):
            if problem == 76 and len(minimum_windows(a, b)) != 1:
                continue
            yield [a, b], 0, "original"
    elif problem == 97:
        for a, b in product(words("ab", 0, 3), repeat=2):
            for target in words("ab", 0, 6):
                yield [a, b, target], 0, "original"
    elif problem == 139:
        dictionary = ["a", "b", "aa", "ab", "ba", "bb"]
        for mask in range(1, 64):
            chosen = [word for bit, word in enumerate(dictionary) if mask & (1 << bit)]
            for text in words("ab", 1, 5):
                yield [text, *chosen], 0, "original"
    elif problem == 150:
        operands = [str(value) for value in range(-2, 3)]
        for operand in operands:
            yield [operand], 0, "original"
        for count in (1, 2):
            for values in product(operands, repeat=count + 1):
                for ops in product("+-*/", repeat=count):
                    shapes = [[values[0], values[1], ops[0]]] if count == 1 else [
                        [values[0], values[1], ops[0], values[2], ops[1]],
                        [values[0], values[1], values[2], ops[0], ops[1]]]
                    for tokens in shapes:
                        try:
                            rpn_value(tokens)
                        except ValueError:
                            continue
                        yield tokens, 0, "original"
    elif problem == 424:
        for text in words("AB", 1, 8):
            for budget in range(len(text) + 1):
                yield [text], budget, "original"


def cases(document):
    strict(document, {"tag", "schema", "family", "small_domains", "cases", "native_diagnostics"}, "text cases")
    if document["tag"] != "WZAUDIT" or type(document["schema"]) is not int or document["schema"] != 1 or document["family"] != "text-algorithms":
        raise ValueError("unsupported text cases")
    if document["small_domains"] != list(IDS) or any(type(value) is not int for value in document["small_domains"]):
        raise ValueError("text small domains must name exact consumed family")
    if not isinstance(document["cases"], list) or not isinstance(document["native_diagnostics"], list):
        raise ValueError("text case inventories must be lists")
    diagnostic_names = document["native_diagnostics"]
    expected_diagnostics = {f"lc{problem}-native-primary-example" for problem in IDS} | {"lc3-native-scalar-grapheme-boundary"}
    if any(not isinstance(name, str) for name in diagnostic_names) or len(diagnostic_names) != 18 or set(diagnostic_names) != expected_diagnostics:
        raise ValueError("expected exact18 declared native diagnostics")
    answer = []
    names = set()
    for row in document["cases"]:
        strict(row, {"name", "problem", "domain", "parameter", "strings"}, "text case")
        if not isinstance(row["name"], str) or not row["name"] or row["name"] in names or row["domain"] not in ("original", "extension") or not isinstance(row["strings"], list):
            raise ValueError("invalid text case")
        strings = ["".join(scalar(value) for value in materialize(recipe)) for recipe in row["strings"]]
        values = encode_strings(strings)
        validate_input(row["problem"], values, row["parameter"], row["domain"] == "original")
        names.add(row["name"])
        answer.append(dict(row, numbers=values, analytic=None, native_diagnostic=False))
    by_name = {row["name"]: row for row in answer}
    for problem, (parameter, strings) in NATIVE_EXAMPLES.items():
        row = by_name.get(f"lc{problem}-native-primary-example")
        if row is None or row["problem"] != problem or row["parameter"] != parameter or row["domain"] != "original" or row["numbers"] != encode_strings(strings):
            raise ValueError("native primary diagnostic input differs from fixed contract")
    scalar_row = by_name.get("lc3-native-scalar-grapheme-boundary")
    if scalar_row is None or scalar_row["problem"] != 3 or scalar_row["parameter"] != 0 or scalar_row["domain"] != "extension" or scalar_row["numbers"] != encode_strings(["e\u0301"]):
        raise ValueError("native scalar diagnostic input differs from fixed contract")
    for problem in IDS:
        for index, (strings, parameter, domain) in enumerate(small_inputs(problem)):
            values = encode_strings(strings)
            validate_input(problem, values, parameter, domain == "original")
            name = f"small-{problem}-{index}"
            if name in names:
                raise ValueError("duplicate text generated identity")
            names.add(name)
            answer.append({"name": name, "problem": problem, "domain": domain, "parameter": parameter,
                           "numbers": values, "analytic": None, "native_diagnostic": False})
    by_name = {row["name"]: row for row in answer}
    for name in diagnostic_names:
        if name not in by_name:
            raise ValueError("native diagnostic missing consumed case")
        by_name[name]["native_diagnostic"] = True
    return answer
