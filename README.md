Rustor
======

Rustor fixes PHP code. It is a port of [Rector](https://github.com/rectorphp/rector) to Rust, built on top of
[reco](https://github.com/TomasVotruba/reco) - the Go port of Rector - and a PHP parser written in Rust.

No PHP runtime, no Composer install. The parser reads PHP source into an AST, rules rewrite the tree in place, and the
printer writes it back with formatting, comments and whitespace preserved.

Status
------

| Rector package | Ported rules |
|---|---:|
| rector-phpunit | 106 |

Every rule is a 1:1 port of its reco counterpart and carries reco's test cases.

Known gap: reco rules can take a project-wide class registry. Rustor rules see only the classes of the current file
for now, so a parent or child class declared in another file is not taken into account.

Layout
------

- `src/rector.rs` - the `Rule` trait, `FileContext` and `Rector`, which applies an ordered set of rules to one file.
- `src/rule/<package>/` - the rules, one file per rule, e.g. `src/rule/phpunit/assert_not_operator.rs`.
- `src/rule/internal/` - analysis and edits shared by the rules (node walking, docblocks, types, PHPUnit calls and mocks).
- `src/classsignature.rs` - method signatures collected across the project, for rules that need a parent's signature.
- `src/testing.rs` - test helpers, `assert_rule(&rule, source, expected)`.

Development
-----------

The parser is a path dependency, checked out next to this repository:

```bash
cargo build
cargo test
```
