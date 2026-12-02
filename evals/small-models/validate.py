#!/usr/bin/env python3
"""Check the small-model eval set. Python 3.9+, standard library only.

    python3 evals/small-models/validate.py

Checks that every case parses, ids are unique, referenced notes exist, schemas use
only the supported keywords, expected answers validate against their schema or tool,
scoring rules are well formed, and each expected answer scores as a pass against
itself. Prints the number of cases per category. Exits non-zero on any error.

`score_case(case, answer)` is the reference scorer described in README.md; the
benchmark harness can import it.
"""
import datetime
import json
import re
import sys
import unicodedata
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
NOTES_DIR = HERE / "notes"
CATEGORIES = {"typed_decision": "dec", "extraction": "ext", "tool_call": "tool"}
NOTE_REF = re.compile(r"\{\{note:([^{}]+)\}\}")

SCHEMA_KEYWORDS = {
    "type", "enum", "properties", "required", "additionalProperties", "items",
    "minimum", "maximum", "minLength", "minItems", "maxItems", "uniqueItems",
    "pattern", "format", "description",
}
VALUE_RULES = {"exact", "casefold", "text", "tag", "path", "folder", "numeric",
               "contains_all", "any"}
ARRAY_RULES = {"unordered"}
# Tools whose `path` argument must name an existing note, and the one that must not.
PATH_MUST_EXIST = {"read_note", "append_to_note", "get_backlinks", "set_property", "complete_task"}
PATH_MUST_NOT_EXIST = {"create_note"}


# --------------------------------------------------------------------------- schema

def _is_type(value, t):
    if t == "null":
        return value is None
    if t == "boolean":
        return isinstance(value, bool)
    if t == "integer":
        return isinstance(value, int) and not isinstance(value, bool)
    if t == "number":
        return isinstance(value, (int, float)) and not isinstance(value, bool)
    if t == "string":
        return isinstance(value, str)
    if t == "array":
        return isinstance(value, list)
    if t == "object":
        return isinstance(value, dict)
    raise ValueError(f"unknown type {t!r}")


def check_schema(schema, where):
    """Return errors for keywords outside the supported subset."""
    errs = []
    if not isinstance(schema, dict):
        return [f"{where}: schema is not an object"]
    for k in schema:
        if k not in SCHEMA_KEYWORDS:
            errs.append(f"{where}: unsupported schema keyword {k!r}")
    if "type" not in schema and "enum" not in schema:
        errs.append(f"{where}: schema needs 'type' or 'enum'")
    for name, sub in schema.get("properties", {}).items():
        errs += check_schema(sub, f"{where}/properties/{name}")
    if "items" in schema:
        errs += check_schema(schema["items"], f"{where}/items")
    for r in schema.get("required", []):
        if r not in schema.get("properties", {}):
            errs.append(f"{where}: required {r!r} is not a property")
    if schema.get("type") == "object" and schema.get("additionalProperties") is not False:
        errs.append(f"{where}: objects must set additionalProperties to false")
    return errs


def validate(value, schema, where="$"):
    """Return a list of errors; empty means the value is valid."""
    errs = []
    if "enum" in schema and value not in schema["enum"]:
        return [f"{where}: {value!r} not in enum"]
    if "type" in schema:
        types = schema["type"] if isinstance(schema["type"], list) else [schema["type"]]
        if not any(_is_type(value, t) for t in types):
            return [f"{where}: {value!r} is not of type {schema['type']}"]
    if value is None:
        return errs
    if isinstance(value, str):
        if len(value) < schema.get("minLength", 0):
            errs.append(f"{where}: string shorter than minLength")
        if "pattern" in schema and not re.search(schema["pattern"], value):
            errs.append(f"{where}: {value!r} does not match {schema['pattern']}")
        if schema.get("format") == "date":
            try:
                ok = re.fullmatch(r"\d{4}-\d{2}-\d{2}", value) and datetime.date.fromisoformat(value)
            except ValueError:
                ok = False
            if not ok:
                errs.append(f"{where}: {value!r} is not a YYYY-MM-DD date")
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        if "minimum" in schema and value < schema["minimum"]:
            errs.append(f"{where}: {value} < minimum")
        if "maximum" in schema and value > schema["maximum"]:
            errs.append(f"{where}: {value} > maximum")
    if isinstance(value, list):
        if len(value) < schema.get("minItems", 0):
            errs.append(f"{where}: fewer than minItems")
        if "maxItems" in schema and len(value) > schema["maxItems"]:
            errs.append(f"{where}: more than maxItems")
        if schema.get("uniqueItems"):
            seen = [json.dumps(v, sort_keys=True) for v in value]
            if len(seen) != len(set(seen)):
                errs.append(f"{where}: items are not unique")
        if "items" in schema:
            for i, v in enumerate(value):
                errs += validate(v, schema["items"], f"{where}/{i}")
    if isinstance(value, dict):
        props = schema.get("properties", {})
        for r in schema.get("required", []):
            if r not in value:
                errs.append(f"{where}: missing required {r!r}")
        for k, v in value.items():
            if k in props:
                errs += validate(v, props[k], f"{where}/{k}")
            elif schema.get("additionalProperties") is False:
                errs.append(f"{where}: unexpected property {k!r}")
    return errs


# --------------------------------------------------------------------------- scoring

def _nfc(s):
    return unicodedata.normalize("NFC", s)


def norm_casefold(s):
    return " ".join(_nfc(s).casefold().split())


def norm_text(s):
    s = norm_casefold(s).replace("[[", " ").replace("]]", " ")
    return " ".join(re.sub(r"[^\w]+", " ", s).split())


def norm_tag(s):
    return norm_casefold(s).lstrip("#")


def norm_path(s):
    s = _nfc(s).strip().replace("\\", "/")
    while s.startswith("./"):
        s = s[2:]
    s = s.lstrip("/")
    return s if s.lower().endswith(".md") else s + ".md"


def norm_folder(s):
    return _nfc(s).strip().replace("\\", "/").strip("/")


def _rule(spec):
    return (spec, None) if isinstance(spec, str) else (spec["rule"], spec.get("values"))


def match_value(expected, actual, spec):
    """Compare one scalar under a value rule."""
    rule, values = _rule(spec)
    if rule == "any":
        return True
    if rule == "numeric":
        try:
            return float(actual) == float(expected)
        except (TypeError, ValueError):
            return False
    if rule == "contains_all":
        return isinstance(actual, str) and all(norm_casefold(v) in norm_casefold(actual) for v in values)
    if isinstance(expected, str):
        if not isinstance(actual, str):
            return False
        fn = {"exact": lambda s: _nfc(s).strip(), "casefold": norm_casefold, "text": norm_text,
              "tag": norm_tag, "path": norm_path, "folder": norm_folder}[rule]
        return fn(expected) == fn(actual)
    if isinstance(expected, bool) or expected is None:
        return actual is expected
    if isinstance(expected, (int, float)):
        return isinstance(actual, (int, float)) and not isinstance(actual, bool) and actual == expected
    return expected == actual


def _rule_for(rules, pointer):
    for pat, spec in rules.items():
        if re.fullmatch(re.escape(pat).replace(r"\*", r"[^/]+"), pointer):
            return spec
    return None


def match(expected, actual, rules, pointer=""):
    """Compare a whole answer. rules maps JSON pointers ('*' = any array index) to rules."""
    spec = _rule_for(rules, pointer)
    if isinstance(expected, dict):
        if not isinstance(actual, dict) or set(actual) != set(expected):
            return False
        return all(match(expected[k], actual[k], rules, f"{pointer}/{k}") for k in expected)
    if isinstance(expected, list):
        if not isinstance(actual, list) or len(actual) != len(expected):
            return False
        if spec == "unordered":
            left = list(range(len(actual)))
            for e in expected:
                hit = next((i for i in left if match(e, actual[i], rules, f"{pointer}/0")), None)
                if hit is None:
                    return False
                left.remove(hit)
            return True
        return all(match(e, a, rules, f"{pointer}/{i}") for i, (e, a) in enumerate(zip(expected, actual)))
    return match_value(expected, actual, spec or "exact")


def load_tools():
    return {t["name"]: t for t in json.loads((HERE / "tools.json").read_text(encoding="utf-8"))}


def score_case(case, answer, tools=None):
    """Return (valid, correct) for a model answer to a case.

    typed_decision and extraction: answer is the parsed JSON object.
    tool_call: answer is {"name": ..., "arguments": {...}} for the first call made.
    """
    scoring = case.get("scoring", {})
    if case["category"] != "tool_call":
        valid = not validate(answer, case["schema"])
        return valid, valid and match(case["expected"], answer, scoring.get("rules", {}))
    tools = tools or load_tools()
    tool = tools.get(answer.get("name")) if isinstance(answer, dict) else None
    if tool is None or answer["name"] not in case["tools"]:
        return False, False
    args = answer.get("arguments", {})
    if validate(args, tool["parameters"]):
        return False, False
    exp = case["expected"]
    if answer["name"] != exp["name"]:
        return True, False
    arg_rules = scoring.get("args", {})
    for k, v in exp["arguments"].items():
        if k not in args or not match(v, args[k], {"": arg_rules[k]} if k in arg_rules else {}):
            return True, False
    required = set(tool["parameters"].get("required", []))
    for k in args:
        if k not in exp["arguments"] and (k in required or k in scoring.get("forbidden_args", [])):
            return True, False
    return True, True


# --------------------------------------------------------------------------- checks

def note_text(path):
    return (NOTES_DIR / path).read_text(encoding="utf-8")


def check_rules(case, where):
    errs = []
    scoring = case.get("scoring", {})
    if case["category"] == "tool_call":
        for k, spec in scoring.get("args", {}).items():
            if k not in case["expected"]["arguments"]:
                errs.append(f"{where}: arg rule for {k!r} not in expected arguments")
            rule, values = _rule(spec)
            if rule not in VALUE_RULES:
                errs.append(f"{where}: unknown rule {rule!r}")
            if (rule == "contains_all") != bool(values):
                errs.append(f"{where}: contains_all needs values, other rules take none")
            if rule == "contains_all" and not match_value(None, case["expected"]["arguments"][k], spec):
                errs.append(f"{where}: expected {k!r} does not contain its own values")
        for k in scoring.get("forbidden_args", []):
            if k in case["expected"]["arguments"]:
                errs.append(f"{where}: forbidden arg {k!r} is in expected")
        return errs
    pointers = set()

    def walk(v, p):
        pointers.add(p)
        if isinstance(v, dict):
            for k, x in v.items():
                walk(x, f"{p}/{k}")
        elif isinstance(v, list):
            for x in v:
                walk(x, f"{p}/*")
    walk(case["expected"], "")
    for p, spec in scoring.get("rules", {}).items():
        rule, _ = _rule(spec)
        if p not in pointers:
            errs.append(f"{where}: rule pointer {p!r} matches nothing in expected")
        if rule not in VALUE_RULES | ARRAY_RULES or rule == "contains_all":
            errs.append(f"{where}: unknown or unsupported rule {rule!r} at {p!r}")
    return errs


def check_path_arg(name, args, where):
    if "path" not in args:
        return []
    exists = (NOTES_DIR / norm_path(args["path"])).is_file()
    if name in PATH_MUST_EXIST and not exists:
        return [f"{where}: {name} path {args['path']!r} is not a note"]
    if name in PATH_MUST_NOT_EXIST and exists:
        return [f"{where}: {name} path {args['path']!r} already exists"]
    return []


def check_case(case, tools):
    cid = case.get("id", "?")
    errs = []
    for key in ("id", "category", "notes", "messages", "expected", "scoring_notes"):
        if key not in case:
            errs.append(f"{cid}: missing field {key!r}")
    if errs:
        return errs
    cat = case["category"]
    if cat not in CATEGORIES:
        return [f"{cid}: unknown category {cat!r}"]
    if not re.fullmatch(CATEGORIES[cat] + r"-\d{3}", cid):
        errs.append(f"{cid}: id must look like {CATEGORIES[cat]}-NNN")

    # Notes: every placeholder is listed, every listed note exists and is used.
    refs = set()
    for m in case["messages"]:
        if m.get("role") not in {"system", "user", "assistant", "tool"}:
            errs.append(f"{cid}: bad message role {m.get('role')!r}")
        refs |= set(NOTE_REF.findall(m.get("content", "")))
    if refs != set(case["notes"]):
        errs.append(f"{cid}: notes field {sorted(case['notes'])} != placeholders {sorted(refs)}")
    for n in refs | set(case["notes"]):
        if not (NOTES_DIR / n).is_file():
            errs.append(f"{cid}: referenced note {n!r} does not exist")
    if case["messages"][-1]["role"] not in {"user", "tool"}:
        errs.append(f"{cid}: last message must be from the user or a tool")

    if cat == "tool_call":
        offered = case.get("tools", [])
        for t in offered:
            if t not in tools:
                errs.append(f"{cid}: offered tool {t!r} not in tools.json")
        exp = case["expected"]
        if set(exp) != {"name", "arguments"} or exp.get("name") not in offered:
            errs.append(f"{cid}: expected must be {{name, arguments}} with an offered tool")
            return errs
        errs += [f"{cid}: {e}" for e in validate(exp["arguments"], tools[exp["name"]]["parameters"])]
        errs += check_path_arg(exp["name"], exp["arguments"], cid)
        for m in case["messages"]:
            for call in m.get("tool_calls", []):
                if call["name"] not in tools:
                    errs.append(f"{cid}: history calls unknown tool {call['name']!r}")
                else:
                    errs += [f"{cid}: history: {e}" for e in validate(call["arguments"], tools[call["name"]]["parameters"])]
        if exp["name"] == "complete_task" and not errs:
            needle = norm_casefold(exp["arguments"]["task"])
            open_tasks = [l for l in note_text(norm_path(exp["arguments"]["path"])).splitlines()
                          if l.lstrip().startswith("- [ ]")]
            hits = [l for l in open_tasks if needle in norm_casefold(l)]
            if len(hits) != 1:
                errs.append(f"{cid}: complete_task text matches {len(hits)} open tasks, not 1")
            for k in ("task",):
                spec = case.get("scoring", {}).get("args", {}).get(k)
                if spec:
                    _, values = _rule(spec)
                    if sum(all(norm_casefold(v) in norm_casefold(l) for v in values) for l in open_tasks) != 1:
                        errs.append(f"{cid}: complete_task scoring values match more or less than one open task")
    else:
        if "schema" not in case:
            return errs + [f"{cid}: missing schema"]
        errs += check_schema(case["schema"], f"{cid}: schema")
        errs += [f"{cid}: expected: {e}" for e in validate(case["expected"], case["schema"])]
        if not json.dumps(case["schema"], ensure_ascii=False, indent=2) in case["messages"][-1]["content"]:
            errs.append(f"{cid}: the user message does not show the answer schema")
    errs += check_rules(case, cid)
    if not errs:
        valid, correct = score_case(case, case["expected"], tools)
        if not (valid and correct):
            errs.append(f"{cid}: expected answer does not score as correct against itself")
    return errs


def main():
    tools = load_tools()
    errs = []
    for name, t in tools.items():
        errs += check_schema(t["parameters"], f"tools.json: {name}")
    cases, ids = [], Counter()
    for n, line in enumerate((HERE / "cases.jsonl").read_text(encoding="utf-8").splitlines(), 1):
        if not line.strip():
            continue
        try:
            case = json.loads(line)
        except json.JSONDecodeError as e:
            errs.append(f"cases.jsonl:{n}: does not parse: {e}")
            continue
        cases.append(case)
        ids[case.get("id")] += 1
        errs += check_case(case, tools)
    errs += [f"duplicate id {i!r}" for i, c in ids.items() if c > 1]
    used = {n for c in cases for n in c.get("notes", [])}
    for p in sorted(NOTES_DIR.glob("*.md")):
        if p.name not in used:
            print(f"note not referenced by any case: {p.name}")

    counts = Counter(c.get("category") for c in cases)
    print("cases per category:")
    for cat in CATEGORIES:
        print(f"  {cat:15} {counts.get(cat, 0)}")
    print(f"  {'total':15} {len(cases)}")
    print(f"notes: {len(list(NOTES_DIR.glob('*.md')))}, tools: {len(tools)}")
    if errs:
        print(f"\n{len(errs)} error(s):")
        for e in errs:
            print("  " + e)
        return 1
    print("OK")
    return 0


if __name__ == "__main__":
    sys.exit(main())
