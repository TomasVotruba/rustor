#!/usr/bin/env python3
"""Fails when rustor and Rector write different PHP for the same rule.

Usage: scripts/compare_output.py <rustor-binary> <rector-binary> <corpus-dir> [--jobs 2]

Applies the rules, a group of them at a time, with both tools, to copies of <corpus-dir>/src and compares
every file. Fails when a single file differs, naming the rules of its group. A `@return $this` only rustor keeps
is no difference, see "Rector parity" in the README.
"""

import argparse
import difflib
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

RULES = [
    r"Rector\CodeQuality\Rector\Assign\CombinedAssignRector",
    r"Rector\CodeQuality\Rector\BooleanAnd\RepeatedAndNotEqualToNotInArrayRector",
    r"Rector\CodeQuality\Rector\BooleanNot\NegatedAndsToPositiveOrsRector",
    r"Rector\CodeQuality\Rector\BooleanNot\SimplifyDeMorganBinaryRector",
    r"Rector\CodeQuality\Rector\BooleanOr\RepeatedOrEqualToInArrayRector",
    r"Rector\CodeQuality\Rector\Catch_\ThrowWithPreviousExceptionRector",
    r"Rector\CodeQuality\Rector\Class_\ConvertStaticToSelfRector",
    r"Rector\CodeQuality\Rector\Equal\UseIdenticalOverEqualWithSameTypeRector",
    r"Rector\CodeQuality\Rector\Expression\InlineIfToExplicitIfRector",
    r"Rector\CodeQuality\Rector\FuncCall\ChangeArrayPushToArrayAssignRector",
    r"Rector\CodeQuality\Rector\FuncCall\InlineIsAInstanceOfRector",
    r"Rector\CodeQuality\Rector\FuncCall\UnwrapSprintfOneArgumentRector",
    r"Rector\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector",
    r"Rector\CodeQuality\Rector\Identical\SimplifyArraySearchRector",
    r"Rector\CodeQuality\Rector\Identical\SimplifyConditionsRector",
    r"Rector\CodeQuality\Rector\If_\SimplifyIfReturnBoolRector",
    r"Rector\CodingStyle\Rector\Assign\SplitDoubleAssignRector",
    r"Rector\CodingStyle\Rector\Closure\ClosureDelegatingCallToFirstClassCallableRector",
    r"Rector\CodingStyle\Rector\FuncCall\FunctionFirstClassCallableRector",
    r"Rector\CodingStyle\Rector\FuncCall\StrictArraySearchRector",
    r"Rector\CodingStyle\Rector\String_\SimplifyQuoteEscapeRector",
    r"Rector\DeadCode\Rector\ClassMethod\RemoveMixedDocblockOverruledByNativeTypeRector",
    r"Rector\DeadCode\Rector\ClassMethod\RemoveNullTagValueNodeRector",
    r"Rector\DeadCode\Rector\ClassMethod\RemoveUselessParamTagRector",
    r"Rector\DeadCode\Rector\ClassMethod\RemoveUselessReturnTagRector",
    r"Rector\DeadCode\Rector\ClassMethod\RemoveVoidDocblockFromMagicMethodRector",
    r"Rector\DeadCode\Rector\Concat\RemoveConcatAutocastRector",
    r"Rector\DeadCode\Rector\Foreach_\RemoveUnusedForeachKeyRector",
    r"Rector\DeadCode\Rector\If_\RemoveUnusedNonEmptyArrayBeforeForeachRector",
    r"Rector\DeadCode\Rector\Plus\RemoveDeadZeroAndOneOperationRector",
    r"Rector\DeadCode\Rector\PropertyProperty\RemoveNullPropertyInitializationRector",
    r"Rector\DeadCode\Rector\Property\RemoveUselessVarTagRector",
    r"Rector\EarlyReturn\Rector\If_\RemoveAlwaysElseRector",
    r"Rector\Php55\Rector\Class_\ClassConstantToSelfClassRector",
    r"Rector\Php70\Rector\MethodCall\ThisCallOnStaticMethodToStaticCallRector",
    r"Rector\Php70\Rector\Ternary\TernaryToNullCoalescingRector",
    r"Rector\Php74\Rector\If_\IfToNullCoalescingAssignRector",
    r"Rector\Php80\Rector\Catch_\RemoveUnusedVariableInCatchRector",
    r"Rector\Php80\Rector\FuncCall\ClassOnObjectRector",
    r"Rector\Php80\Rector\Ternary\GetDebugTypeRector",
    r"Rector\Php83\Rector\FuncCall\DynamicClassConstFetchRector",
    r"Rector\TypeDeclaration\Rector\ClassMethod\AddReturnTypeDeclarationBasedOnParentClassMethodRector",
    r"Rector\TypeDeclaration\Rector\Closure\AddClosureNeverReturnTypeRector",
    r"Rector\TypeDeclaration\Rector\Closure\AddClosureVoidReturnTypeWhereNoReturnRector",
]

# Rector takes about a minute per run however few rules it has, so several rules share one
GROUPS = [RULES[start::8] for start in range(8)]

CONFIG = """<?php
return Rector\\Config\\RectorConfig::configure()
    ->withPaths([__DIR__ . '/src'])
    ->withCache(__DIR__ . '/cache')
    ->withRules([%s]);
"""


def execute(command, directory):
    process = subprocess.run(command, cwd=directory, capture_output=True, text=True)
    if process.returncode != 0:
        sys.exit(f"{' '.join(map(str, command))} failed:\n{process.stdout}\n{process.stderr}")


def short_name(rule):
    return rule.rsplit("\\", 1)[-1]


def php_files(directory):
    return {str(path.relative_to(directory)): path.read_bytes() for path in directory.rglob("*.php")}


def is_kept_this_tag(rector_lines, rustor_lines):
    """Whether rustor only keeps `@return $this` tags, with the empty line above, that Rector removes."""
    changed = [line for line in difflib.ndiff(rector_lines, rustor_lines) if line[0] in "+-"]
    return all(line[0] == "+" and line[1:].strip() in ("*", "* @return $this") for line in changed)


def compare(rules, args):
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
                (directory / "rector.php").write_text(CONFIG % ", ".join(f"\\{rule}::class" for rule in rules))
                execute([args.rector, "process", "--no-progress-bar", "--no-diffs"], directory)
            else:
                options = [option for rule in rules for option in ("--rule", short_name(rule))]
                execute([args.rustor, "run", "--no-import-names", *options, "src"], directory)
            outputs.append(php_files(directory / "src"))

    rector, rustor = outputs
    changed = [sum(output[path] != original[path] for path in original) for output in outputs]
    differences = {}
    for path in sorted(original):
        if rector[path] != rustor[path]:
            lines = [output[path].decode(errors="replace").splitlines() for output in outputs]
            if is_kept_this_tag(*lines):
                continue
            differences[path] = "\n".join(
                difflib.unified_diff(*lines, f"rector/{path}", f"rustor/{path}", lineterm="")
            )
    return changed, differences


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("rustor", type=Path)
    parser.add_argument("rector", type=Path)
    parser.add_argument("corpus", type=Path)
    parser.add_argument("--jobs", type=int, default=2, help="groups compared at once")
    args = parser.parse_args()
    # the tools run in the copies, resolve the paths first
    args.rustor, args.rector, args.corpus = (path.resolve() for path in (args.rustor, args.rector, args.corpus))

    with ThreadPoolExecutor(args.jobs) as pool:
        results = list(pool.map(lambda rules: compare(rules, args), GROUPS))

    total = 0
    for rules, ((rector_count, rustor_count), differences) in zip(GROUPS, results):
        names = ", ".join(map(short_name, rules))
        print(f"{names}: Rector changed {rector_count}, rustor {rustor_count}, {len(differences)} files differ")
        for diff in differences.values():
            print(f"\n{diff}\n")
        total += len(differences)

    print(f"{total} files differ, expected 0")
    return 1 if total else 0


if __name__ == "__main__":
    sys.exit(main())
