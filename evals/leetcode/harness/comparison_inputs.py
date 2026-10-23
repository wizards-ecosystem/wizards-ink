"""WZAUDIT: strict integer recipes and transports shared by the comparison families."""


def strict(value, keys, where):
    if not isinstance(value, dict) or set(value) != set(keys):
        raise ValueError(f"{where}: expected exactly {sorted(keys)}")
    return value



def integer(value, where):
    if type(value) is not int:
        raise ValueError(f"{where}: expected integer")
    return value



def materialize(recipe):
    if not isinstance(recipe, dict):
        raise ValueError("recipe must be an object")
    kind = recipe.get("kind")
    if kind == "literal":
        strict(recipe, {"kind", "values"}, "literal recipe")
        if not isinstance(recipe["values"], list):
            raise ValueError("literal values must be a list")
        return recipe["values"].copy()
    if kind == "repeat":
        strict(recipe, {"kind", "pattern", "count"}, "repeat recipe")
        count = integer(recipe["count"], "repeat count")
        if count < 0 or not isinstance(recipe["pattern"], list) or not recipe["pattern"]:
            raise ValueError("invalid repeat recipe")
        return recipe["pattern"] * count
    if kind == "range":
        strict(recipe, {"kind", "start", "stop", "step"}, "range recipe")
        for name in ("start", "stop", "step"):
            integer(recipe[name], name)
        if not recipe["step"]:
            raise ValueError("range step cannot be zero")
        return list(range(recipe["start"], recipe["stop"], recipe["step"]))
    if kind == "concat":
        strict(recipe, {"kind", "parts"}, "concat recipe")
        if not isinstance(recipe["parts"], list):
            raise ValueError("concat parts must be a list")
        return [value for part in recipe["parts"] for value in materialize(part)]
    raise ValueError("unknown recipe kind")


def vector(values, cursor):
    if cursor >= len(values):
        raise ValueError("missing vector count")
    size = integer(values[cursor], "vector count")
    cursor += 1
    if size < 0 or size > len(values) - cursor:
        raise ValueError("invalid vector count")
    return values[cursor:cursor + size], cursor + size


def vectors(values, cursor):
    if cursor >= len(values) or values[cursor] < 0:
        raise ValueError("missing vector-list count")
    rows, cursor = [], cursor + 1
    for _ in range(values[cursor - 1]):
        row, cursor = vector(values, cursor)
        rows.append(row)
    return rows, cursor


def tree(values, cursor):
    """Breadth-first slots: tag 0 is null, tag 1 is followed by a label; the
    children of the j-th present node occupy slots 2*j+1 and 2*j+2."""
    if cursor >= len(values):
        raise ValueError("missing tree slot count")
    size = integer(values[cursor], "tree slot count")
    cursor += 1
    if size < 0 or size > len(values) - cursor:
        raise ValueError("invalid tree slot count")
    slots, nodes, available = [], [], 1
    for _ in range(size):
        if not available or cursor >= len(values):
            raise ValueError("orphan or missing tree slot")
        tag = values[cursor]
        cursor += 1
        available -= 1
        if tag == 0:
            slots.append(None)
        elif tag == 1 and cursor < len(values):
            slots.append(len(nodes))
            nodes.append([values[cursor], None, None])
            cursor += 1
            available += 2
        else:
            raise ValueError("invalid tree tag or missing label")
    if size and (slots[0] is None or slots[-1] is None):
        raise ValueError("tree root and last canonical slot must be present")
    for index, node in enumerate(nodes):
        node[1:] = [slots[child] if child < size else None for child in (2 * index + 1, 2 * index + 2)]
    return nodes, cursor


def tree_wire(nodes, root=0):
    if not nodes or root is None:
        return [0]
    queue, slots = [root], []
    for index in queue:
        if index is None:
            slots.append([0])
        else:
            value, left, right = nodes[index]
            slots.append([1, value])
            queue.extend((left, right))
    while slots[-1] == [0]:
        slots.pop()
    return [len(slots), *[v for slot in slots for v in slot]]


def identities(problems):
    return (tuple(sorted(problems)),
            {number: set(row.get("helpers", ())) for number, row in problems.items() if row.get("helpers")},
            {number: set(row.get("declarations", ())) for number, row in problems.items() if row.get("declarations")})


def admitted(problems, problem, numbers, parameter, original=True):
    integer(parameter, "parameter")
    if original is not True:
        raise ValueError("this family declares only primary-domain cases")
    if type(problem) is not int or problem not in problems or not isinstance(numbers, list):
        raise ValueError("unknown problem or invalid payload")
    for value in numbers:
        integer(value, "payload value")
    data = problems[problem]["decode"](numbers)
    if not problems[problem].get("uses_parameter") and parameter != 0:
        raise ValueError("unused parameter must be zero")
    problems[problem]["admit"](data, parameter)
    return data


def expectation(problems, problem, numbers, parameter, analytic=None):
    if analytic is not None:
        raise ValueError("this family has no analytic bypass")
    data = admitted(problems, problem, numbers, parameter)
    return problems[problem]["expect"](data, parameter)


def checked_output(problems, problem, numbers, parameter, output, original=True, analytic=None):
    if original is not True or not isinstance(output, list) or any(type(v) is not int for v in output):
        raise ValueError("only strict integer primary outputs are admitted")
    data = admitted(problems, problem, numbers, parameter)
    want = expectation(problems, problem, numbers, parameter, analytic)
    check = problems[problem].get("check")
    if check is not None:
        check(data, parameter, output, want)
    elif output != problems[problem]["encode"](want):
        raise ValueError("wrong complete answer")


def inventory(document, family, problems):
    strict(document, {"tag", "schema", "family", "cases", "small_domains", "maximum_domains", "native_diagnostics"}, f"{family} cases")
    ids = sorted(problems)
    if document["tag"] != "WZAUDIT" or type(document["schema"]) is not int or document["schema"] != 1 or document["family"] != family:
        raise ValueError(f"unsupported {family} inventory")
    for key in ("small_domains", "maximum_domains"):
        if document[key] != ids or any(type(v) is not int for v in document[key]):
            raise ValueError("generated domains must name exact family")
    if not isinstance(document["cases"], list) or document["native_diagnostics"] != [f"lc{v}-native-primary-example" for v in ids]:
        raise ValueError("invalid cases or fixed native inventory")
    answer, names = [], set()
    for row in document["cases"]:
        strict(row, {"name", "problem", "domain", "parameter", "input"}, f"{family} case")
        if not isinstance(row["name"], str) or not row["name"] or row["name"] in names or row["domain"] != "original":
            raise ValueError("invalid primary case identity")
        values = materialize(row["input"])
        admitted(problems, row["problem"], values, row["parameter"])
        names.add(row["name"])
        answer.append(dict(row, numbers=values, analytic=None, native_diagnostic=row["name"] in document["native_diagnostics"]))
    by_name = {row["name"]: row for row in answer}
    for number in ids:
        values, parameter = problems[number]["native"]
        row = by_name.get(f"lc{number}-native-primary-example")
        if row is None or row["problem"] != number or row["parameter"] != parameter or row["numbers"] != values:
            raise ValueError("native input differs from authorized frozen payload")
    for number in ids:
        for prefix, generated in (("small", problems[number]["small"]()), ("maximum", problems[number]["maximum"]())):
            for label, values, parameter in generated:
                name = f"{prefix}-{number}-{label}"
                if name in names:
                    raise ValueError("duplicate generated identity")
                admitted(problems, number, values, parameter)
                names.add(name)
                answer.append({"name": name, "problem": number, "domain": "original", "parameter": parameter,
                               "numbers": values, "analytic": None, "native_diagnostic": False})
    return answer

