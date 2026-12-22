"""Suggest rules for a module: python3 suggest.py MODULE OUT_DIR

Combine the module's functions and a few built-ins into short terms, evaluate
them on random inputs, and keep the equations and orderings that always hold.
Rank them by how many automatic mutations of the module they notice.
Needs a `tessera` built with hook.patch, named by TESSERA_HOOK.
"""
import concurrent.futures as futures
import hashlib
import itertools
import json
import os
import pathlib
import random
import re
import subprocess
import sys
import tempfile

HERE = pathlib.Path(__file__).parent
HOOK = os.environ.get("TESSERA_HOOK", "/home/bob/.cache/linear.gNvCbV/target-terms/release/tessera")
DRAWS = 400
MAX_SIZE = 5  # functions, variables and constants in one term
MAX_TERMS = 12000
MAX_MUTANTS = 80
MAX_RULES = 10
WORKERS = 48
# Types for generic definitions, which have no signature to read.
SUPPLIED = json.loads((HERE / "signatures.json").read_text())


# --- types -----------------------------------------------------------------
def split_top(text, separators):
    parts, depth, last = [], 0, 0
    for i, c in enumerate(text):
        if c in "(⟨[":
            depth += 1
        elif c in ")⟩]":
            depth -= 1
        elif depth == 0 and c in separators:
            parts.append(text[last:i])
            last = i + 1
    return [p.strip() for p in parts + [text[last:]] if p.strip()]


class Module:
    def __init__(self, name, text):
        self.name, self.text = name, text
        self.aliases, self.variants = {}, {}
        for m in re.finditer(r"^type (\w+) ← (.*)$", text, re.M):
            body = m[2].split("  #")[0].strip()
            if body.startswith("⟨"):
                self.aliases[m[1]] = body
            elif "|" in body or re.match(r"[A-Z]\w*\(", body):
                self.variants[m[1]] = body
            else:
                self.aliases[m[1]] = body
        self.functions = {}
        for m in re.finditer(r"^([a-z]\w*)\(([^)\n]*)\)( : (.*?))?(?: ←.*)?$", text, re.M):
            signature = m[4] or SUPPLIED.get(name, {}).get(m[1])
            if not signature or "→" not in signature:
                continue
            args, result = signature.rsplit("→", 1)
            args = [] if args.strip() == "()" else split_top(args, "×")
            if "→" in "".join(args):
                continue
            self.functions[m[1]] = ([self.norm(a) for a in args], self.norm(result))

    def norm(self, ty):
        """One spelling per type, with aliases expanded."""
        ty = " ".join(ty.split())
        while ty.startswith("(") and ty.endswith(")") and len(split_top(ty[1:-1], ",")) == 1:
            if split_top(ty, " ") != [ty]:
                break
            ty = ty[1:-1].strip()
        if ty in self.aliases:
            return self.norm(self.aliases[ty])
        if ty.startswith("⟨"):
            fields = [f.split(":", 1) for f in split_top(ty[1:-1], "∥")]
            return "⟨" + " ∥ ".join(f"{n.strip()}: {self.norm(t)}" for n, t in fields) + "⟩"
        if ty.startswith("("):
            return "(" + ", ".join(self.norm(t) for t in split_top(ty[1:-1], ",")) + ")"
        words = split_top(ty, " ")
        if len(words) == 1:
            return ty
        rest = [self.norm(w) for w in words[1:]]
        return " ".join([words[0]] + [f"({r})" if len(split_top(r, " ")) > 1 else r for r in rest])

    def drawable(self, ty):
        if ty.startswith("⟨"):
            return all(self.drawable(f.split(":", 1)[1].strip()) for f in split_top(ty[1:-1], "∥"))
        if ty.startswith("("):
            return all(self.drawable(t) for t in split_top(ty[1:-1], ","))
        words = split_top(ty, " ")
        if len(words) > 1:
            return words[0] in ("Seq", "Option", "Result", "Map", "Set") and all(
                self.drawable(self.norm(w)) for w in words[1:])
        if ty in self.variants:
            payloads = re.findall(r"\(([^()]*)\)", self.variants[ty])
            return all(self.drawable(self.norm(p)) for p in payloads if p)
        return ty in ("Int", "Real", "Bool", "Rune", "String", "Bytes", "Unit")


# --- terms: ("var", name) | ("const", text) | (function, *arguments) ----------
def size(t):
    return 1 if t[0] in ("var", "const") else 1 + sum(map(size, t[1:]))


def variables(t):
    if t[0] == "var":
        return {t[1]}
    return set() if t[0] == "const" else set().union(set(), *map(variables, t[1:]))


def heads(t):
    return set() if t[0] in ("var", "const") else {t[0]}.union(*map(heads, t[1:]))


def show(t):
    if t[0] in ("var", "const"):
        return t[1]
    if t[0].startswith("."):
        return f"{show(t[1])}{t[0]}"
    if t[0] == "[]":
        return f"[{show(t[1])}]"
    return f"{t[0]}({', '.join(map(show, t[1:]))})"


def constants_in(t):
    if t[0] == "const":
        return 1
    return 0 if t[0] == "var" else sum(map(constants_in, t[1:]))


def reading_cost(rule):
    """How much there is to read. Constants inside a call and distinct variables
    make a rule look more accidental."""
    left, _, right, requirement = rule
    inner = constants_in(left) + (0 if right[0] == "const" else constants_in(right))
    return (size(left) + size(right) + 2 * inner + len(variables(left) | variables(right))
            + (2 if requirement else 0) + (1 if rule[1] == "≤" else 0))


def match(pattern, term, found):
    if pattern[0] == "var":
        return found.setdefault(pattern[1], term) == term
    if pattern[0] == "const" or term[0] in ("var", "const"):
        return pattern == term
    return pattern[0] == term[0] and len(pattern) == len(term) and all(
        match(p, t, found) for p, t in zip(pattern[1:], term[1:]))


def built_ins(types):
    """Functions every module may use, at the types it mentions."""
    found = {}
    for ty in types:
        words = split_top(ty, " ")
        if ty == "String":
            found["length", ty] = ("length", [ty], "Int")
            found["joined", ty] = ("joined", [ty, ty], ty)
        if words[0] == "Seq":
            item = words[1][1:-1] if words[1].startswith("(") and len(split_top(words[1][1:-1], " ")) > 1 and "," not in words[1] else words[1]
            found["length", ty] = ("length", [ty], "Int")
            tag = "".join(c for c in ty if c.isalnum())
            found["both", ty] = (f"both{tag}", [ty, ty], ty)
            if item in ("Int", "Real", "String"):
                found["sort", ty] = ("sort", [ty], ty)
        if words[0] == "Result":
            found["isOk", ty] = ("isOk", [ty], "Bool")
        if ty.startswith("⟨"):
            for field in split_top(ty[1:-1], "∥"):
                name, kind = field.split(":", 1)
                found["." + name.strip(), ty] = ("." + name.strip(), [ty], kind.strip())
    return list(found.values())


def helpers(functions):
    text = ""
    for name, args, _ in functions:
        if name == "joined":
            text += '\njoined(a, b) : String × String → String ← f"{a}{b}"\n'
        if name.startswith("both"):
            text += f"\n{name}(a, b) : {args[0]} × {args[0]} → {args[0]} ← trialSeq.append(a, b)\n"
    return text


# --- evaluation --------------------------------------------------------------
class Evaluator:
    def __init__(self, module, names, extra):
        self.names, self.extra = names, extra
        words = {json.loads(f'"{w}"') if "\\u" not in w else w for w in re.findall(r'(?<!f)"((?:[^"\\\n{}]|\\[nrt"\\])*)"', module.text)}
        words |= {json.loads(f'"{w}"') for w in re.findall(r"'([^'\\]|\\[nrt\\])'", module.text)}
        ints = {int(n) for n in re.findall(r"(?<![\w.])\d{1,18}(?![\w.])", module.text)}
        self.dictionary = json.dumps([sorted(w for w in words if 0 < len(w) <= 32), sorted(ints)])

    def source(self, text, terms):
        text = "use std.seq as trialSeq\n" + text + self.extra
        generators = ", ".join(f"{n}: {t}" for n, t in self.names.items())
        for i, t in enumerate(terms):
            text += f'\nproperty "t{i}"\n  for {generators}\n    assert {show(t)} = {show(t)}\n'
        return text

    def batch(self, text, terms, seed):
        with tempfile.TemporaryDirectory(dir="/dev/shm") as folder:
            folder = pathlib.Path(folder)
            (folder / "m.tes").write_text(self.source(text, terms))
            (folder / "dict").write_text(self.dictionary)
            env = dict(os.environ, TESSERA_TERMS=str(DRAWS), TESSERA_DICT=str(folder / "dict"))
            try:
                run = subprocess.run([HOOK, "test", "m.tes", "--json", "--seed", str(seed)],
                                     cwd=folder, env=env, capture_output=True, text=True, timeout=120)
                cases = json.loads(run.stdout)["cases"]
            except (subprocess.TimeoutExpired, json.JSONDecodeError):
                self.error = "timeout or parse error"
                if len(terms) == 1:
                    return [None]
                half = len(terms) // 2
                return self.batch(text, terms[:half], seed) + self.batch(text, terms[half:], seed)
        values = []
        for case in cases:
            detail = case.get("detail", "")
            values.append(json.loads(detail) if detail.startswith("[") else None)
            if not detail.startswith("["):
                self.error = detail
        return values

    def run(self, jobs, pool, seed=0, width=100):
        """jobs: list of (module text, terms). One list of values per job."""
        parts = [(j, i, text, terms[i:i + width]) for j, (text, terms) in enumerate(jobs)
                 for i in range(0, len(terms), width)]
        results = [[] for _ in jobs]
        for (j, _, _, _), found in zip(parts, pool.map(lambda p: self.batch(p[2], p[3], seed), parts)):
            results[j] += found
        return results


# --- automatic mutations, used only for ranking --------------------------------
SWAPS = [(" < ", " ≤ "), (" ≤ ", " < "), (" > ", " ≥ "), (" ≥ ", " > "), (" = ", " ≠ "), (" ≠ ", " = "),
         (" + ", " - "), (" - ", " + "), (" × ", " + "), (" ÷ ", " × "), (" and ", " or "), (" or ", " and "),
         ("true", "false"), ("false", "true"), ("Some(", "None() → "), ("sort(", "("), ("0", "1"), ("1", "0"), ("1", "2")]


def mutants(module):
    found = set()
    lines = module.text.split("\n")
    for number, line in enumerate(lines):
        if re.match(r"\s*(#|use |type )", line) or not line.strip():
            continue
        start = 0
        header = re.match(r"^[a-z]\w*\([^)]*\)( : .*?)?( ←|$)", line)
        if header:
            start = header.end()
        for old, new in SWAPS:
            at = line.find(old, start)
            while at >= 0:
                if not (old in "01" and re.match(r"[\w.]", line[at + 1:at + 2] + line[at - 1:at])):
                    changed = line[:at] + new + line[at + len(old):]
                    found.add("\n".join(lines[:number] + [changed] + lines[number + 1:]))
                at = line.find(old, at + 1)
        for m in re.finditer(r"if (.+?) then (.+?) else (.+?)(?=[)⟩]|$)", line[start:]):
            changed = line[:start + m.start()] + f"if {m[1]} then {m[3]} else {m[2]}" + line[start + m.end():]
            found.add("\n".join(lines[:number] + [changed] + lines[number + 1:]))
    found = sorted(found - {module.text})
    random.Random(0).shuffle(found)
    return found[:MAX_MUTANTS]


# --- the search -----------------------------------------------------------------
def clean(value):
    return None if value.startswith("!") else re.sub(r"(?<![\w.\"])-0(?![\w.])", "0", value[1:])


def search(module, pool, log):
    own = [(n, a, r) for n, (a, r) in module.functions.items()]
    types = sorted({t for _, a, r in own for t in a + [r]})
    fields = {f.split(":", 1)[1].strip() for t in types if t.startswith("⟨") for f in split_top(t[1:-1], "∥")}
    generic = built_ins(sorted(set(types) | fields))
    names = {}
    for ty in sorted({t for _, a, _ in own for t in a}):
        if module.drawable(ty):
            stem = {"Int": "n", "Real": "x", "String": "s", "Bool": "flag", "Rune": "rune"}.get(ty, "")
            for copy in range(2):
                names[f"{stem or 'v' + str(len(names) - copy)}{'ab'[copy]}"] = ty
    constants = [("const", c) for c in ('""', "0", "1") if {'"': "String"}.get(c[0], "Int") in types]
    kinds = {("var", n): t for n, t in names.items()}
    kinds.update({c: "String" if c[1] == '""' else "Int" for c in constants})
    evaluator = Evaluator(module, names, helpers(generic))
    values, classes, equations = {}, {}, []
    levels = {1: list(kinds)}

    def admit(terms):
        """Evaluate, and keep one term for each distinct behaviour."""
        kept = []
        for t, found in zip(terms, evaluator.run([(module.text, terms)], pool)[0]):
            if found is None:
                continue
            values[t] = [clean(v) for v in found]
            key = (kinds[t], hashlib.sha1(repr(values[t]).encode()).digest())
            if key in classes:
                equations.append((t, classes[key]))
            else:
                classes[key] = t
                kept.append(t)
        return kept

    levels[1] = admit(levels[1])
    total = 0
    for level in range(2, MAX_SIZE + 1):
        terms = []
        for name, args, result in own + generic:
            if not args:
                if level == 2:
                    terms.append((name,))
                    kinds[terms[-1]] = result
                continue
            for sizes in itertools.product(range(1, level), repeat=len(args)):
                if sum(sizes) != level - 1:
                    continue
                pools = [[t for t in levels.get(s, []) if kinds[t] == ty] for s, ty in zip(sizes, args)]
                for chosen in itertools.product(*pools):
                    t = (name, *chosen)
                    kinds[t] = result
                    terms.append(t)
        own_names = {n for n, _, _ in own}
        # A term with none of the module's functions says nothing about it.
        terms.sort(key=lambda t: (not heads(t) & own_names, hashlib.sha1(show(t).encode()).digest()))
        terms = terms[:max(0, MAX_TERMS - total)]
        total += len(terms)
        levels[level] = admit(terms)
        # Drop a built-in that repeats one of the module's functions.
        for name, args, _ in list(generic):
            for t, rep in equations:
                pair = {t[0]: t, rep[0]: rep}
                if name in pair and len(pair) == 2:
                    other = next(k for k in pair if k != name)
                    if other in own_names and pair[name][1:] == pair[other][1:] and all(a[0] == "var" for a in pair[name][1:]) and len(set(pair[name][1:])) == len(args):
                        generic = [g for g in generic if g[0] != name]
                        for known in levels.values():
                            known[:] = [k for k in known if name not in heads(k)]
        log(f"size {level}: {len(terms)} terms, {len(levels[level])} new behaviours")
    return names, kinds, values, classes, equations, evaluator, own


def conditions(names):
    """Requirements to try when a term can fail."""
    found = [None]
    ints = [n for n, t in names.items() if t == "Int"]
    sized = [n for n, t in names.items() if t == "String" or t.startswith("Seq ")]
    found += [f"length({n}) > 0" for n in sized]
    found += [f"{n} ≥ 0" for n in ints] + [f"{n} > 0" for n in ints]
    found += [f"0 ≤ {i} ≤ length({s})" for i in ints for s in sized]
    found += [f"0 ≤ {n} ≤ 1" for n, t in names.items() if t == "Real"]
    return found


def suggest(name, out):
    module = Module(name, (HERE / "modules" / f"{name}.tes").read_text())
    log_lines = []

    def log(line):
        log_lines.append(line)
        print(f"{name}: {line}", flush=True)

    with futures.ThreadPoolExecutor(WORKERS) as pool:
        names, kinds, values, classes, equations, evaluator, own = search(module, pool, log)
        own_names = {n for n, _, _ in own}
        requirements = conditions(names)
        masks = {None: list(range(DRAWS))}
        checks = [("const", c) for c in requirements[1:]]
        for c, found in zip(requirements[1:], evaluator.run([(module.text, [("const", f"(if {c} then 1 else 0)") for c in requirements[1:]])], pool)[0]):
            masks[c] = [i for i, v in enumerate(found or []) if v == "=1"]
        masks = {c: m for c, m in masks.items() if len(m) >= 25}

        rules = []  # (left, operator, right, requirement)
        for left, right in equations:
            if None not in values[left]:
                rules.append((left, "=", right, None))
        for t, found in values.items():
            if len(set(found)) == 1 and found[0] is not None and t[0] not in ("var", "const") and variables(t):
                value = found[0].replace("None()", "None").replace("None", "None()")
                if re.fullmatch(r'true|false|-?\d+|"[^"\\]*"|None\(\)|\[\]', value):
                    rules.append((t, "=", ("const", value), None))
        # Terms that fail on some inputs may agree wherever a requirement holds.
        for c, mask in masks.items():
            if c is None:
                continue
            groups = {}
            for t, found in values.items():
                part = [found[i] for i in mask]
                if None not in part and kinds[t] not in module.variants:
                    groups.setdefault((kinds[t], tuple(part)), []).append(t)
            for group in groups.values():
                group.sort(key=lambda t: (size(t), show(t)))
                for t in group[1:]:
                    if None in values[t] or None in values[group[0]]:
                        rules.append((t, "=", group[0], c))
        # Orderings between numbers.
        for ty in ("Int", "Real"):
            numeric = [t for t, found in values.items() if kinds[t] == ty and None not in found and size(t) <= 4]
            numbers = {t: [float(v) for v in values[t]] for t in numeric}
            for a, b in itertools.permutations(numeric, 2):
                if size(a) + size(b) <= 6 and variables(a) | variables(b) and all(x <= y for x, y in zip(numbers[a], numbers[b])):
                    rules.append((a, "≤", b, None))
        log(f"{len(rules)} rules hold on {DRAWS} draws")

        # Drop rules about nothing here, and instances of smaller rules.
        rules = [r for r in rules if (heads(r[0]) | heads(r[2])) & own_names]
        rules.sort(key=lambda r: (r[1] != "=", r[3] is not None, size(r[0]) + size(r[2]), show(r[0])))
        kept = []
        for rule in rules:
            def instance(general):
                if general[1] != rule[1] or general[3] not in (None, rule[3]):
                    return False
                sides = [(rule[0], rule[2])] + ([(rule[2], rule[0])] if rule[1] == "=" else [])
                for a, b in sides:
                    found = {}
                    if match(general[0], a, found) and match(general[2], b, found):
                        return True
                return False
            if not any(instance(g) for g in kept):
                kept.append(rule)
            if len(kept) >= 2500:
                break
        log(f"{len(kept)} after removing instances")

        # Check on fresh draws before ranking.
        def holding(text_values, rule):
            left, op, right, c = rule
            for i in masks_for[c]:
                a, b = text_values[left][i], text_values[right][i]
                if a is None or b is None or (a != b if op == "=" else not float(a) <= float(b)):
                    return False
            return True

        terms = sorted({t for r in kept for t in (r[0], r[2])}, key=show)
        needed = [c for c in masks if c]
        for seed in (101, 102, 103):
            found = evaluator.run([(module.text, terms + [("const", f"(if {c} then 1 else 0)") for c in needed])], pool, seed)[0]
            table = {t: [clean(v) for v in f] if f else [None] * DRAWS for t, f in zip(terms, found)}
            masks_for = {None: range(DRAWS), **{c: [i for i, v in enumerate(f or []) if v == "=1"] for c, f in zip(needed, found[len(terms):])}}
            kept = [r for r in kept if holding(table, r)]
        log(f"{len(kept)} after 1200 fresh draws")

        terms = sorted({t for r in kept for t in (r[0], r[2])}, key=show)
        changed = mutants(module)
        base = {t: values.get(t) or [clean("=" + t[1])] * DRAWS for t in terms}
        masks_for = {None: range(DRAWS), **masks}
        caught = {r: set() for r in kept}
        usable = 0
        for m, found in enumerate(evaluator.run([(text, terms) for text in changed], pool)):
            table = {t: [clean(v) for v in f] if f else None for t, f in zip(terms, found)}
            if any(v is None for v in table.values()):
                continue  # does not type-check
            usable += table != base
            for rule in kept:
                if not holding(table, rule):
                    caught[rule].add(m)
        log(f"{len(changed)} mutations, {usable} change some term")
    chosen, seen, twice = [], set(), set()
    remaining = list(kept)
    while remaining and len(chosen) < MAX_RULES:
        # A mutation noticed once already still counts a little, so that one
        # rule is not the only guard.
        def score(r):
            new = len(caught[r] - seen) + 0.25 * len((caught[r] & seen) - twice)
            return new / reading_cost(r) ** 1.5, -reading_cost(r), show(r[0])

        best = max(remaining, key=score)
        if not caught[best] - twice:
            break
        chosen.append(best)
        twice |= caught[best] & seen
        seen |= caught[best]
        remaining.remove(best)
    log(f"{len(chosen)} suggested, noticing {len(seen)} mutations")

    out = pathlib.Path(out)
    out.mkdir(parents=True, exist_ok=True)
    text = evaluator.extra
    for i, (left, op, right, c) in enumerate(chosen):
        used = variables(left) | variables(right) | {n for n in names if c and re.search(rf"\b{n}\b", c)}
        generators = ", ".join(f"{n}: {names[n]}" for n in names if n in used) or "unused: Int"
        text += f'\nproperty "{name} {i + 1}"\n  for {generators}\n'
        text += f"    requires {c}\n" if c else ""
        text += f"    assert {show(left)} {op} {show(right)}\n"
    (out / f"{name}.tes").write_text(text)
    (out / f"{name}.log").write_text("\n".join(log_lines) + "\n")
    everything = sorted(kept, key=lambda r: -len(caught[r]))
    (out / f"{name}.all").write_text("\n".join(
        f"{len(caught[r]):3} {show(r[0])} {r[1]} {show(r[2])}" + (f"   if {r[3]}" if r[3] else "") for r in everything) + "\n")


if __name__ == "__main__":
    suggest(sys.argv[1], sys.argv[2])
