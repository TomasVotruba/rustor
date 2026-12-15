#!/usr/bin/env python3
"""Fails when rustor and Rector write different PHP for the same rule.

Usage: scripts/compare_output.py <rustor-binary> <rector-binary> <corpus-dir> [--jobs 2]

Applies each rule alone, with both tools, to copies of <corpus-dir>/src and compares every file. Known differences
are listed in scripts/output-differences.txt. A difference missing there fails, and so does a listed one that is gone.
"""

import argparse
import difflib
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KNOWN_FILE = Path(__file__).with_name("output-differences.txt")

RULES = [
    r"Rector\CodeQuality\Rector\Assign\CombinedAssignRector",
    r"Rector\CodeQuality\Rector\BooleanNot\SimplifyDeMorganBinaryRector",
    r"Rector\CodeQuality\Rector\If_\SimplifyIfReturnBoolRector",
    r"Rector\CodingStyle\Rector\Assign\SplitDoubleAssignRector",
    r"Rector\CodingStyle\Rector\FuncCall\StrictArraySearchRector",
    r"Rector\CodingStyle\Rector\String_\SimplifyQuoteEscapeRector",
    r"Rector\DeadCode\Rector\PropertyProperty\RemoveNullPropertyInitializationRector",
    r"Rector\Php70\Rector\Ternary\TernaryToNullCoalescingRector",
    r"Rector\Php74\Rector\If_\IfToNullCoalescingAssignRector",
    r"Rector\Php80\Rector\FuncCall\ClassOnObjectRector",
    r"Rector\TypeDeclaration\Rector\Closure\AddClosureVoidReturnTypeWhereNoReturnRector",
]

CONFIG = """<?php
return Rector\\Config\\RectorConfig::configure()
    ->withPaths([__DIR__ . '/src'])
    ->withCache(__DIR__ . '/cache')
    ->withRules([\\%s::class]);
"""


def execute(command, directory):
    process = subprocess.run(command, cwd=directory, capture_output=True, text=True)
    if process.returncode != 0:
        sys.exit(f"{' '.join(map(str, command))} failed:\n{process.stdout}\n{process.stderr}")


def php_files(directory):
    return {str(path.relative_to(directory)): path.read_bytes() for path in directory.rglob("*.php")}


def compare(rule, args):
    """Number of files Rector and rustor changed, and the diff of each file they disagree on."""
    original = php_files(args.corpus / "src")
    with tempfile.TemporaryDirectory() as temporary:
        outputs = []
        for tool in ("rector", "rustor"):
            directory = Path(temporary, tool)
            shutil.copytree(args.corpus / "src", directory / "src")
            # both tools read the PHP version from it
            shutil.copy(args.corpus / "composer.json", directory)
            if tool == "rector":
                (directory / "rector.php").write_text(CONFIG % rule)
                execute([args.rector, "process", "--no-progress-bar", "--no-diffs"], directory)
            else:
                name = rule.rsplit("\\", 1)[-1]
                execute([args.rustor, "run", "--no-import-names", "--rule", name, "src"], directory)
            outputs.append(php_files(directory / "src"))

    rector, rustor = outputs
    changed = [sum(output[path] != original[path] for path in original) for output in outputs]
    differences = {}
    for path in sorted(original):
        if rector[path] != rustor[path]:
            lines = [output[path].decode(errors="replace").splitlines() for output in outputs]
            differences[path] = "\n".join(
                difflib.unified_diff(*lines, f"rector/{path}", f"rustor/{path}", lineterm="")
            )
    return changed, differences


def known_differences():
    lines = KNOWN_FILE.read_text(encoding="utf-8").splitlines()
    return {tuple(line.split()) for line in lines if line and not line.startswith("#")}


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("rustor", type=Path)
    parser.add_argument("rector", type=Path)
    parser.add_argument("corpus", type=Path)
    parser.add_argument("--jobs", type=int, default=2, help="rules compared at once")
    args = parser.parse_args()
    # the tools run in the copies, resolve the paths first
    args.rustor, args.rector, args.corpus = (path.resolve() for path in (args.rustor, args.rector, args.corpus))

    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(lambda rule: compare(rule, args), RULES))

    found = set()
    known = known_differences()
    for rule, ((rector_count, rustor_count), differences) in zip(RULES, results):
        name = rule.rsplit("\\", 1)[-1]
        print(f"{name}: Rector changed {rector_count}, rustor {rustor_count}, {len(differences)} files differ")
        for path, diff in differences.items():
            found.add((name, path))
            if (name, path) not in known:
                print(f"\nNew difference:\n{diff}\n")

    gone = sorted(known - found)
    for name, path in gone:
        print(f"Difference is gone, remove it from {KNOWN_FILE.name}: {name} {path}")

    new = found - known
    print(f"{len(found)} differences, {len(new)} new, {len(gone)} gone")
    return 1 if new or gone else 0


if __name__ == "__main__":
    sys.exit(main())
