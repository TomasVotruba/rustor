#!/usr/bin/env python3
"""Fails unless rustor has exactly the sets of Rector, each with exactly the same rules.

Usage: scripts/compare_sets.py <rector-src> [<rector-phpunit> <rector-symfony> ...]

Reads the set configs of each Rector repository (config/set or config/sets) and compares them with
the sets in src/set.rs. A set is named by its file name, e.g. php80.php -> php80,
prefixed by its directory or package when the file name repeats, e.g. phpunit-composer-based. Only rules
registered with ->rule(), ->rules() or ->withRules() count, also in sets imported by ->withSets([__DIR__ . '/...']),
configured rules and other imported sets are skipped.
A Rector class maps to the rustor ids of scripts/rector-classes.txt (reco's parity/rules/ported.txt),
otherwise to its name without "Rector", compared ignoring dashes and case.
RUSTOR_ONLY lists the rules rustor keeps in a set on purpose, where Rector dropped its less safe version.
"""

import os
import re
import sys

RUSTOR_SET_FILE = os.path.join(os.path.dirname(__file__), "..", "src", "set.rs")
RECTOR_CLASSES_FILE = os.path.join(os.path.dirname(__file__), "rector-classes.txt")

# set to the rules Rector has no longer there, as rustor's version checks more
RUSTOR_ONLY = {
    "dead-code": ["remove-unused-public-method-param"],
}


def normalize(rule):
    return rule.replace("-", "").lower()


def ported_ids():
    """Short Rector class name to the rustor ids ported from it."""
    ids = {}
    with open(RECTOR_CLASSES_FILE, encoding="utf-8") as handle:
        for line in handle:
            fields = line.split()
            if len(fields) != 2 or line.startswith("#"):
                continue
            for class_name in fields[1].split(","):
                ids.setdefault(class_name.rsplit("\\", 1)[-1], []).append(fields[0])
    return ids


PORTED_IDS = ported_ids()


def rector_ids(class_name):
    return [normalize(rule) for rule in PORTED_IDS.get(class_name, [re.sub(r"Rector$", "", class_name)])]


def bracket_body(text, start):
    """The text between the "[" at start and its matching "]"."""
    depth = 0
    for index in range(start, len(text)):
        if text[index] == "[":
            depth += 1
        elif text[index] == "]":
            depth -= 1
            if depth == 0:
                return text[start + 1 : index]
    return ""


def classes(text):
    """Rule classes, without commented-out ones."""
    return re.findall(r"\\?(\w+Rector)::class", re.sub(r"(?m)^\s*//.*$", "", text))


def level_rules(rector_src, level):
    path = os.path.join(rector_src, "src", "Config", "Level", level + ".php")
    with open(path, encoding="utf-8") as handle:
        text = handle.read()
    match = re.search(r"const (?:array )?RULES\s*=\s*\[", text)
    return classes(bracket_body(text, match.end() - 1)) if match else []


def set_rules(text, rector_src, directory):
    rules = []
    for match in re.finditer(r"->withSets\(\s*\[", text):
        for file in re.findall(r"__DIR__\s*\.\s*'/([\w./-]+\.php)'", bracket_body(text, match.end() - 1)):
            with open(os.path.join(directory, file), encoding="utf-8") as handle:
                rules += set_rules(handle.read(), rector_src, os.path.dirname(os.path.join(directory, file)))
    for match in re.finditer(r"->(?:rules|withRules)\(\s*(\[|(\w+Level)::RULES)", text):
        if match.group(2):
            rules += level_rules(rector_src, match.group(2))
        else:
            rules += classes(bracket_body(text, match.start(1)))
    rules += re.findall(r"->rule\(\s*\\?(\w+Rector)::class", text)
    return rules


def php_version_sets(rector_src, known):
    """Sets php52 to php86, emptied in Rector, read from the "// PHP X.Y" groups of php-version-based.php."""
    path = os.path.join(rector_src, "config", "set", "php-version-based.php")
    with open(path, encoding="utf-8") as handle:
        text = handle.read()
    match = re.search(r"->rules\(\s*\[", text)
    sets = []
    for group in re.split(r"//\s*PHP\s+", bracket_body(text, match.end() - 1))[1:]:
        version = re.match(r"(\d)\.(\d)", group)
        name = f"php{version.group(1)}{version.group(2)}"
        if name not in known:
            sets.append((name, "src", classes(group)))
    return sets


def rector_sets(repositories):
    rector_src = repositories[0]
    found = []
    for repository in repositories:
        package = os.path.basename(os.path.normpath(repository)).removeprefix("rector-")
        for directory in ("config/set", "config/sets"):
            root = os.path.join(repository, directory)
            for path, _, files in os.walk(root):
                for file in sorted(files):
                    if not file.endswith(".php"):
                        continue
                    with open(os.path.join(path, file), encoding="utf-8") as handle:
                        rules = set_rules(handle.read(), rector_src, path)
                    if rules:
                        parent = os.path.basename(path)
                        prefix = package if parent in ("set", "sets") else parent
                        found.append((file[: -len(".php")], prefix, rules))
    found += php_version_sets(rector_src, [name for name, _, _ in found])
    names = [name for name, _, _ in found]
    sets = {}
    for name, prefix, rules in found:
        if names.count(name) > 1:
            name = f"{prefix}-{name}"
        if name in sets:
            sys.exit(f"duplicate Rector set name {name}")
        sets[name] = {rule_id: rule for rule in rules for rule_id in rector_ids(rule)}
    return sets


def rustor_sets():
    with open(RUSTOR_SET_FILE, encoding="utf-8") as handle:
        text = handle.read()
    constants = {
        match.group(1): re.findall(r'"([^"]+)"', bracket_body(text, match.end() - 1))
        for match in re.finditer(r"const (\w+): &\[&str\] = &\[", text)
    }
    table = re.search(r"pub const SETS: [^=]+= &\[", text)
    entries = re.findall(r'\("([^"]+)",\s*(\w+)\)', bracket_body(text, table.end() - 1))
    return {name: {normalize(rule): rule for rule in constants[constant]} for name, constant in entries}


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    rector = rector_sets(sys.argv[1:])
    rustor = rustor_sets()
    errors = []
    for name in sorted(rector.keys() - rustor.keys()):
        errors.append(f"set {name}: missing in rustor ({len(rector[name])} rules)")
    for name in sorted(rustor.keys() - rector.keys()):
        errors.append(f"set {name}: not a Rector set")
    for name in sorted(rector.keys() & rustor.keys()):
        for rule in sorted(rector[name].keys() - rustor[name].keys()):
            errors.append(f"set {name}: missing {rector[name][rule]}")
        allowed = {normalize(rule) for rule in RUSTOR_ONLY.get(name, [])}
        for rule in sorted(rustor[name].keys() - rector[name].keys() - allowed):
            errors.append(f"set {name}: extra {rustor[name][rule]}")
    for error in errors:
        print(error)
    matching = len(rector.keys() & rustor.keys())
    print(f"\n{len(rector)} Rector sets, {len(rustor)} rustor sets, {matching} in both, {len(errors)} differences")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
