# CLAUDE.md

See [AGENTS.md](AGENTS.md).

## Build

- Rustor is used only locally, on Linux. CI runs on `ubuntu-latest` only, no macOS or Windows.
- Build with `cargo build --release`, default profile, no LTO or single codegen unit, to keep builds fast.
