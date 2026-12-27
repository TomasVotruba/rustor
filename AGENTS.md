# AGENTS.md

Guidance for coding agents working in this repository.

## What this is

Rustor is a port of Rector to Rust. Rules are ported from reco, the Go port of Rector
(`github.com/rectorphp/reco`), on top of the `php_parser` crate
(path dependency `../php-parser-in-rust-wt-walk-mut`).

## Porting a rule

- Source: reco `rector/rule/<package>/<dir>/rule.go` and `rule_test.go`.
- Target: `crates/rustor-<package>/src/<snake case of Name()>.rs`, declared in that crate's `lib.rs` (keep the list
  sorted). Each rule set is its own crate, depending only on `rustor-base`, never on another rule crate: a helper two
  crates share moves to `rustor-base`. Rector core rules go by their Rector package: `rustor-type-declaration`
  (TypeDeclaration, TypeDeclarationDocblocks), `rustor-code-quality` (CodeQuality, EarlyReturn, Renaming, Removing,
  Transform, ...), `rustor-dead-code` (DeadCode, Privatization, Visibility), `rustor-coding-style` (CodingStyle and
  the docblock cleanups), `rustor-php` (Php52 to Php86) and `rustor-carbon`.
  The struct implements `rustor_base::rector::Rule` and returns the same `name()` as Go's `Name()`.
- `crates/rustor-fixture-rules` ports the rules Rector's own tests declare in their `Source` directories, so their
  fixtures run. They are in no set and no rule list: only a rector.php naming the test class in full runs one.
- Behavior must match Go exactly: same edge cases, same printed output.
  One exception: a changed call in a chain keeps its own line, never joined to the call before - unless Rector's
  fixtures show the join, as for the withConsecutive() rules (`phpunit::join_call_to_chain`).
  Another one: a rule adding a return type checks the child classes with `methodreturn::OverrideCheck`, Rector does not.
  Never drop that check to match Rector, see "Rector parity" in the README.
- Port every case of `rule_test.go` verbatim into a `#[cfg(test)] mod tests` using `rustor_base::testing::assert_rule`.
- Shared Go helpers from `rector/rule/internal/<pkg>/` live in `crates/rustor-base/src/rule/internal/<pkg>.rs`. Port only what is used,
  and reuse existing helpers before adding new ones.

## Types

- `crates/rustor-types` holds the type system and knows no rules. `rustor-base` re-exports its modules, so rules import
  them from there. A rule never works out types by itself: what is missing goes into the flow pass.
- `context.types(root, signatures)` gives the exact type of an expression, as PHPStan reads it, narrowed by every check.
  Its `documented(expr)` adds the `@var` of the properties read, as PHPStan's `getType` does; `get` leaves it out.
- `context.object_types(root, registry)` gives the classes of an object, what a class name refers to and whether one
  class is a subtype of another. Where no exact type is known, it answers with the declared one.
- `scope::walk` visits each node with its `Scope`: the class-like and the function around it.
- Without a `vendor/` directory, class lookups fall back to the vendor stubs in
  `crates/rustor-types/src/classsignature/stubs.php`. To add a class there, add its file to
  `scripts/generate_vendor_stubs.php` and run it with the package checkouts its usage line names.

## Rust specifics

- Resolved names are stored on the nodes, no resolved-names map is passed around.
- Tokens are immutable: edits swap in new tokens allocated in the `Arena` from `FileContext`.
- Helpers that read the tree (`Types`, `MockUsage`) borrow it: collect the
  decisions first, then mutate in a second pass, identifying nodes by address.
- For the type of an expression, ask `context.file_object_types(root)` or `context.types(root, signatures)`: the flow
  pass (`flow.rs`) walks the file once for all rules, until one changes the tree. It leaves out what it cannot prove.
  `kind(expr)` gives the one native type, `get(expr)` the exact type, `bound(expr)` the widest one where no exact one
  is proven. Ask with the file root, before the rule's own changes.
- PHPStan's `getNativeType` reads the PHP 8 signatures of the native functions on every PHP version, its `getType`
  the ones of the project's version. A rule porting a `getType` read of a project before PHP 8.0 asks
  `context.file_object_types_before_php80(root)`, which leaves out the functions whose return type 8.0 changed.
- For the expression a local was assigned, ask `localvalue::Values::new(root, context).get(expr)`: the flow pass
  follows it too, and knows it where every path to the read assigned that one.
- `php_parser`'s class registry borrows its parsed file, so rules build one from the current file only.
- Rules needing project-wide data take it through a constructor, e.g. `with_collector(Arc<classsignature::Collector>)`
  or `with_registry(Arc<classresolver::Registry>)` for the class hierarchy (reco's `NewWithRegistry`).

## Style

- Short `//!` module docs and `///` docs, no long comments.
- Idiomatic Rust, no `unwrap` or panics outside tests, lines up to about 120 characters.
- No regex crate: match patterns by hand.

## Before you finish

- `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace` pass - CI runs
  the same checks. While iterating on one crate, `cargo test -p rustor-<package>` rebuilds only that crate.
- CI runs every fixture of the Rector test suites, with the config of its test, and fails on a new difference and on
  a listed fixture that matches now. After a change that fixes some, or to accept a difference, run
  `scripts/compare_fixtures.py --update target/release/rustor <rector repositories>`, which rewrites
  `scripts/fixture-differences.txt`. Add `--diff <part of the path>` to see a difference.
