#!/usr/bin/env python3
"""Count how rustor's changes to a project differ from Rector's, for parity/README.md.

Usage: scripts/parity.py <original> <rector> <rustor> [<rector-3-more-runs>] [--json rector.json] [--write parity]

Each directory is a git copy of the project, the last three changed by a run. --json takes Rector's
`--output-format=json` output, for the rules of the files only Rector changes. --write writes the diffs.

A private property or a class only one of them makes readonly is no difference: rustor decides it on purpose with more
context, as it sees the whole project. A readonly class also drops the readonly of its members, so neither counts.
"""

import argparse
import difflib
import json
import re
import subprocess
from collections import Counter, defaultdict
from pathlib import Path

FUNCTION = re.compile(r"\b(?:function\s*&?\s*(\w*)|fn\s*&?)\s*\(")
READONLY = re.compile(r"\b((?:public|protected|private) )readonly |\breadonly (class\b)")
RETURN_TYPE = re.compile(r"\s*(?:use\s*\([^)]*\)\s*)?:\s*([^{;=]+?)\s*(?:\{|;|=>|$)", re.S)


def signatures(text):
    """Return type and parameters of each function, keyed by name and occurrence."""
    out, seen = {}, Counter()
    for match in FUNCTION.finditer(text):
        name = match.group(1) or ("fn" if match.group(0).startswith("fn") else "closure")
        seen[name] += 1
        start = i = match.end()
        depth = 1
        while i < len(text) and depth:
            if text[i] in "()":
                depth += 1 if text[i] == "(" else -1
            elif text[i] in "'\"":
                end = text.find(text[i], i + 1)
                i = end if end > 0 else i
            i += 1
        params = re.sub(r"/\*.*?\*/", "", text[start : i - 1], flags=re.S)
        params = " ".join(params.replace("\\", "").split()).rstrip(",").replace("( ", "(").replace(" )", ")")
        returned = RETURN_TYPE.match(text[i : i + 300])
        out[f"{name}#{seen[name]}"] = (returned.group(1).strip().replace("\\", "") if returned else None, params)
    return out


def changed(root):
    command = ["git", "-C", root, "diff", "--name-only"]
    names = subprocess.run(command, capture_output=True, text=True, check=True).stdout
    return {name for name in names.split() if name.startswith("src/")}


def read(path):
    """A file's text; a byte that is no UTF-8 survives as a surrogate, as some project files hold Latin-1."""
    return path.read_text(errors="surrogateescape")


def with_rustor_readonly(rector, rustor):
    """Rector's output, with the classes and private properties readonly where rustor makes them."""
    rector, rustor = rector.splitlines(keepends=True), rustor.splitlines(keepends=True)
    stripped = [[READONLY.sub(r"\1\2", line) for line in lines] for lines in (rector, rustor)]
    for start, rustor_start, size in difflib.SequenceMatcher(None, *stripped, autojunk=False).get_matching_blocks():
        rector[start : start + size] = rustor[rustor_start : rustor_start + size]
    return "".join(rector)


def udiff(name, before, after):
    lines = [text.splitlines(keepends=True) for text in (before, after)]
    return "".join(difflib.unified_diff(*lines, "a/" + name, "b/" + name))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("original", type=Path)
    parser.add_argument("rector", type=Path)
    parser.add_argument("rustor", type=Path)
    parser.add_argument("rector_later", type=Path, nargs="?")
    parser.add_argument("--json", type=Path)
    parser.add_argument("--write", type=Path)
    args = parser.parse_args()

    by_rector, by_rustor = changed(args.rector), changed(args.rustor)
    rustor_texts = {name: read(args.rustor / name) for name in by_rector | by_rustor}
    rector_texts = {
        name: with_rustor_readonly(read(args.rector / name), text) for name, text in rustor_texts.items()
    }
    equal = {name for name, text in rustor_texts.items() if rector_texts[name] == text}
    both = by_rector & by_rustor
    same = both & equal
    different, rector_only, rustor_only = both - same, by_rector - by_rustor - equal, by_rustor - by_rector - equal
    print(f"changed by Rector {len(by_rector)}\nchanged by rustor {len(by_rustor)}\nsame {len(same)}")
    print(f"different {len(different)}\nRector only {len(rector_only)}\nrustor only {len(rustor_only)}")

    places, files, later = Counter(), defaultdict(set), 0
    for name in sorted(different | rustor_only):
        original, rector, rustor = map(
            signatures, (read(args.original / name), rector_texts[name], rustor_texts[name])
        )
        kinds = set()
        for key in original.keys() & rector.keys() & rustor.keys():
            (rector_type, rector_params), (rustor_type, rustor_params) = rector[key], rustor[key]
            if rector_type != rustor_type:
                kind = "missing" if not rustor_type else "not in Rector" if not rector_type else "other"
                if kind == "not in Rector" and args.rector_later:
                    later += signatures(read(args.rector_later / name)).get(key, (None,))[0] == rustor_type
                places[kind] += 1
                kinds.add(kind)
            if rector_params != rustor_params:
                places["parameters"] += 1
                kinds.add("parameters")
        for kind in kinds or {"body"}:
            files[kind].add((name, len(kinds) <= 1))
    for kind in ["missing", "not in Rector", "other", "parameters", "body"]:
        only = sum(1 for _, alone in files[kind] if alone)
        print(f"{kind}: places {places[kind]} files {len(files[kind])} only this {only}")
    print(f"not in Rector, added by Rector run 3 more times: {later}")

    rules = {}
    if args.json:
        for diff in json.loads(read(args.json))["file_diffs"]:
            rules[diff["file"]] = sorted(rule.rsplit("\\", 1)[-1] for rule in diff["applied_rectors"])
        counts = Counter(rule for name in rector_only for rule in rules.get(name, []))
        for rule, count in sorted(counts.items(), key=lambda item: (-item[1], item[0])):
            print(f"{rule}: {count}")

    if args.write:
        for directory, names in [("different", different), ("rustor-only", rustor_only), ("rector-only", rector_only)]:
            for name in sorted(names):
                path = args.write / directory / (name.removeprefix("src/Illuminate/") + ".diff")
                path.parent.mkdir(parents=True, exist_ok=True)
                header = f"Rector rules: {', '.join(rules.get(name, []))}\n\n" if directory == "rector-only" else ""
                path.write_text(header + udiff(name, rustor_texts[name], rector_texts[name]), errors="surrogateescape")


if __name__ == "__main__":
    main()
