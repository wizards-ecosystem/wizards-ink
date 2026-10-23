"""WZAUDIT: one size rule for the four comparison languages.

A solver region is the solver's own top-level declarations plus every top-level declaration
they name, transitively; methods and impl blocks of an included type come with it. Input
decoding, output framing, observers and `main` are other lines because the solver never
names them. Size is physical nonblank lines that are not comments.
"""

import re

COMMENT = {"wzi": "//", "py": "#", "go": "//", "rs": "//"}
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")


def counted(lines, language):
    return sum(1 for line in lines if line.strip() and not line.strip().startswith(COMMENT[language]))


def declarations(text, language):
    """(name, owner, lines) for each top-level declaration, in order."""
    lines = text.splitlines()
    found, index, pending = [], 0, []
    while index < len(lines):
        line = lines[index]
        if language == "py":
            if line.startswith("@"):
                pending.append(line)
                index += 1
                continue
            match = re.match(r"(def|class)\s+(\w+)|([A-Z_][A-Z0-9_]*)\s*=", line)
            if not match:
                pending, index = [], index + 1
                continue
            end = index + 1
            while end < len(lines) and (not lines[end].strip() or lines[end][0] in " \t#"):
                end += 1
            body = pending + lines[index:end]
            found.append((match[2] or match[3], None, body))
        else:
            if language == "rs" and line.startswith("#["):
                pending.append(line)
                index += 1
                continue
            if language == "wzi":
                match = re.match(r"(?:pub\s+)?(?:fn|struct|enum)\s+(\w+)", line)
                owner = None
                name = match and match[1]
            elif language == "go":
                match = re.match(r"func\s+\((?:\w+\s+)?\*?(\w+)\)\s*(\w+)|func\s+(\w+)|type\s+(\w+)|(?:var|const)\s+(\w+)", line)
                owner = match[1] if match and match[1] else None
                name = match and (match[2] or match[3] or match[4] or match[5])
            else:
                match = re.match(r"(?:pub\s+)?(?:fn|struct|enum|const|static|type)\s+(\w+)|impl(?:<[^>]*>)?\s+(?:\w+(?:<[^>]*>)?\s+for\s+)?(\w+)", line)
                owner = match[2] if match and match[2] else None
                name = match and (match[1] or "impl " + match[2])
            if not match:
                pending, index = [], index + 1
                continue
            end = index
            while lines[end].rstrip().endswith(("{", "(")):
                end += 1
                while end < len(lines) and not lines[end].startswith(("}", ")")):
                    end += 1
            body = pending + lines[index:end + 1]
            found.append((name, owner, body))
            end += 1
        pending, index = [], end
    return found


def solver_lines(text, language, seeds):
    items = declarations(text, language)
    names = {name for name, _, _ in items}
    missing = [seed for seed in seeds if seed not in names]
    if missing:
        raise ValueError(f"{language}: solver declarations not found: {missing}")
    chosen, pending = set(), list(seeds)
    while pending:
        current = pending.pop()
        if current in chosen or current == "main":
            continue
        chosen.add(current)
        for name, owner, body in items:
            if name == current or owner == current:
                for word in WORD.findall("\n".join(body)):
                    if word in names and word not in chosen:
                        pending.append(word)
                for other, other_owner, _ in items:
                    if other_owner == current and other not in chosen:
                        pending.append(other)
    selected = [body for name, owner, body in items if name in chosen or owner in chosen]
    return [line for body in selected for line in body], sorted(chosen)


def measure(text, language, seeds):
    solver = counted(solver_lines(text, language, seeds)[0], language)
    return {"solver_source_lines": solver, "other_source_lines": counted(text.splitlines(), language) - solver}
