# CLAUDE.md

See [AGENTS.md](AGENTS.md).

## Build

- Rustor is used only locally, on Linux. CI runs on `ubuntu-latest` only, no macOS or Windows.
- Build with `cargo build --release`, incremental, no LTO or single codegen unit, to keep builds fast.

## Pull requests

- Always include a PHP example in the PR description: the input code, then a `diff` of what rustor did before the PR and what it does after, so it is clear what the rule does.
- Parity-only changes need no PR: listing or dropping fixtures in `scripts/fixture-differences.txt` because upstream Rector changed them, or refreshing `parity/`. Commit and push those straight to `main`.
