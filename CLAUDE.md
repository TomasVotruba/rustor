# CLAUDE.md

See [AGENTS.md](AGENTS.md).

## Build

- Rustor is used only locally, on Linux. CI runs on `ubuntu-latest` only, no macOS or Windows.
- Build with `cargo build --release`, incremental, no LTO or single codegen unit, to keep builds fast.
- Build times for information, on a 24-thread laptop, January 2027:
  - An edit in one rule takes about 1.5 s, an edit in `rustor-types` about 8 s, as it rebuilds all 15 crates.
  - A full build takes about 50 s on a quiet machine and 110 s on a busy one. It peaks at about 3 GB of memory.
  - `CARGO_BUILD_JOBS=12` is as fast as 24. With 4, a full build takes more than twice as long, edits the same.

## Pull requests

- Always include a PHP example in the PR description: the input code, then a `diff` of what rustor did before the PR and what it does after, so it is clear what the rule does.
- Parity-only changes need no PR: listing or dropping fixtures in `scripts/fixture-differences.txt` because upstream Rector changed them, or refreshing `parity/`. Commit and push those straight to `main`.
