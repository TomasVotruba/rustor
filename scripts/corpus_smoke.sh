#!/usr/bin/env bash
# Applies rustor to <corpus-dir>/src, fails on invalid PHP or when the output does not settle.
# Changes the corpus in place: use a throwaway checkout.
#
# Usage: scripts/corpus_smoke.sh <rustor-binary> <corpus-dir>
set -euo pipefail

# types added in one run feed the next, also within a file as in Rector, so a few passes are expected
MAX_CHANGING_PASSES=6

binary=$(realpath "$1")
cd "$2"

sets=()
for name in type-declaration dead-code php-version-based phpunit-code-quality symfony-code-quality doctrine-code-quality; do
    sets+=(--set "$name")
done

# prints only the files with a syntax error, php -l takes more files since PHP 8.3
lint() {
    find src -name '*.php' -print0 | xargs -0 -P "$(nproc)" -n 50 sh -c \
        'output=$(php -d display_errors=1 -l "$@" 2>&1) || { echo "$output" | grep -v "^No syntax errors"; exit 1; }' sh
}

echo "lint before"
lint

for ((pass = 1; pass <= MAX_CHANGING_PASSES + 1; pass++)); do
    summary=$("$binary" run "${sets[@]}" src 2>&1 >/dev/null) || { echo "$summary"; exit 1; }
    changed=$(sed -n 's/^\([0-9]*\) of [0-9]* files changed$/\1/p' <<<"$summary")
    echo "pass $pass: ${changed:?no summary line} files changed"

    if [ "$changed" -eq 0 ]; then
        if [ "$pass" -eq 1 ]; then
            echo "rustor changed nothing, the test proves nothing"
            exit 1
        fi
        echo "settled, valid PHP"
        exit 0
    fi
    lint
done

echo "still changing files after $MAX_CHANGING_PASSES passes, last one:"
echo "$summary"
exit 1
