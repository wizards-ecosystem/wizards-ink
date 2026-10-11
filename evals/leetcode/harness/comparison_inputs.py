"""WZAUDIT: strict integer recipes consumed by three comparison families."""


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

