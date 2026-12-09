#!/usr/bin/env python3
"""Compares CPU time and peak memory of two rustor binaries on a PHP corpus, fails on a regression.

Usage: scripts/bench.py <base-binary> <head-binary> <corpus-dir> [--runs 5]

Runs both binaries interleaved, in dry-run mode on <corpus-dir>/src, and compares the medians.
"""

import argparse
import os
import statistics
import subprocess
import sys
import time

SETS = [
    "type-declaration",
    "dead-code",
    "php-version-based",
    "phpunit-code-quality",
    "symfony-code-quality",
    "doctrine-code-quality",
]
MAX_CPU_GROWTH = 0.15
MAX_MEMORY_GROWTH = 0.20


def run(binary, corpus):
    """One run: wall seconds, CPU seconds (user + system), peak RSS in MB, the summary line."""
    command = [binary, "run", "--dry-run"]
    for name in SETS:
        command += ["--set", name]
    command.append("src")

    start = time.perf_counter()
    process = subprocess.Popen(
        command, cwd=corpus, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True
    )
    stderr = process.stderr.read()
    process.stderr.close()
    _, status, usage = os.wait4(process.pid, 0)
    wall = time.perf_counter() - start
    # reaped by wait4, tell Popen not to wait again
    process.returncode = os.waitstatus_to_exitcode(status)
    if process.returncode != 0:
        sys.exit(f"{binary} failed with exit code {process.returncode}:\n{stderr}")

    summary = next((line for line in stderr.splitlines() if "files would change" in line), "")
    return wall, usage.ru_utime + usage.ru_stime, usage.ru_maxrss / 1024, summary


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("base")
    parser.add_argument("head")
    parser.add_argument("corpus")
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    # the binaries run inside the corpus, resolve them first
    args.base = os.path.abspath(args.base)
    args.head = os.path.abspath(args.head)

    results = {"base": [], "head": []}
    for index in range(args.runs):
        for label, binary in (("base", args.base), ("head", args.head)):
            results[label].append(run(binary, args.corpus))
            wall, cpu, memory, _ = results[label][-1]
            print(f"run {index + 1} {label}: {wall:.2f} s wall, {cpu:.2f} s CPU, {memory:.0f} MB", file=sys.stderr)

    medians = {
        label: [statistics.median(run[column] for run in runs) for column in range(3)]
        for label, runs in results.items()
    }
    base_wall, base_cpu, base_memory = medians["base"]
    head_wall, head_cpu, head_memory = medians["head"]
    cpu_growth = head_cpu / base_cpu - 1
    memory_growth = head_memory / base_memory - 1

    failures = []
    if cpu_growth > MAX_CPU_GROWTH:
        failures.append(f"CPU time grew {cpu_growth:+.1%}, more than {MAX_CPU_GROWTH:.0%}")
    if memory_growth > MAX_MEMORY_GROWTH:
        failures.append(f"peak memory grew {memory_growth:+.1%}, more than {MAX_MEMORY_GROWTH:.0%}")

    report = "\n".join(
        [
            f"### Benchmark - median of {args.runs} runs, sets: {', '.join(SETS)}",
            "",
            "| | base | head | change |",
            "|---|---:|---:|---:|",
            f"| CPU time | {base_cpu:.2f} s | {head_cpu:.2f} s | {cpu_growth:+.1%} |",
            f"| Peak memory | {base_memory:.0f} MB | {head_memory:.0f} MB | {memory_growth:+.1%} |",
            f"| Wall time | {base_wall:.2f} s | {head_wall:.2f} s | {head_wall / base_wall - 1:+.1%} |",
            f"| Summary | {results['base'][-1][3]} | {results['head'][-1][3]} | |",
            "",
            "\n".join(f"**Regression:** {failure}" for failure in failures) or "No regression.",
            "",
        ]
    )
    print(report)
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        with open(summary_path, "a") as summary:
            summary.write(report)

    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
