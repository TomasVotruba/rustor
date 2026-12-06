Rustor
======

Rustor fixes PHP code. It is a port of [Rector](https://github.com/rectorphp/rector) to Rust: pick rules, and it
rewrites PHP files in place - turning loose assertions into specific ones, replacing deprecated PHPUnit APIs, moving
annotations to attributes.

It is written in Rust on top of its own PHP parser. No PHP runtime, no Composer install, no extensions. Rules are ported
1:1 from [reco](https://github.com/rectorphp/reco), the Go port of Rector, test cases included.

```diff
 final class SomeTest extends \PHPUnit\Framework\TestCase
 {
     public function test()
     {
-        $this->assertTrue(!$value);
+        $this->assertFalse($value);
     }
 }
```

Usage
-----

Rustor is built and run only locally, on Linux. The release build keeps Cargo defaults, no LTO, so it compiles fast.

```bash
cargo build --release

# print the diff, change nothing
target/release/rustor run --set phpunit --dry-run tests

# rewrite the files
target/release/rustor run --set phpunit --set phpunit-upgrade tests

# single rules
target/release/rustor run --rule data-provider-annotation-to-attribute --dry-run tests
```

Directories are walked for `*.php` files, `vendor` directories are skipped. The diff goes to stdout, the summary goes
to stderr: changed files, per-rule counts and files that do not parse.

Sets mirror reco's: `phpunit` (stricter assertions, attributes over annotations), `phpunit-upgrade` (migrations to
newer PHPUnit APIs) and `phpunit-style` (style preferences, some opposite to each other). Repeat `--set` or `--rule` to
combine them. There is no config file yet and the PHP version is not restricted.

`dead-doc` removes docblock tags the native types already say: `remove-redundant-tags` (`@param` and `@return`) and
`remove-useless-var-tag`. For one tag at a time, `--rule remove-useless-param-tag` and `--rule
remove-useless-return-tag` match Rector's single rules.

Names the rules add, like `#[\PHPUnit\Framework\Attributes\DataProvider('items')]`, are imported with a `use` when the
project prefers imports: its coding standard enforces them (PHP-CS-Fixer or Pint `fully_qualified_strict_types` with
`import_symbols`, Slevomat `ReferenceUsedNamesOnly`), or its files import classes of that namespace more often than
they write them fully qualified. A clashing short name keeps the name fully qualified. `--import-names` and
`--no-import-names` override the detection.

Why the changes are safe
------------------------

Every rule refuses to guess, exactly like reco:

- **Requires unanimous evidence.** One call that does not match, one argument of an unknown type - the rule leaves the
  code exactly as it was.
- **Only narrows, never widens.** When the type is not certain, the code is skipped.
- **Respects your PHP version.** A rule that needs PHP 8.0 attributes does nothing on an older target.
- **Preserves formatting.** Nodes are rewritten in place. Comments, whitespace and indentation survive.

Rector parity
-------------

177 rustor rules are ports of Rector rules: 69 of the 405 non-deprecated rules in Rector core (88 reco rules, as
reco merges some Rector rules into one), and all 108 non-deprecated rules in rector-phpunit (100%). Two of the
phpunit ones reco skips:

- `TestListenerToHooksRector` is ported with the hook signatures fixed: the listener's `Test $test` becomes the hook's
  `string $test`, and a listener whose methods read a parameter the hook no longer passes is left alone.
- `ReplaceAtMethodWithDesiredMatcherRector` follows the fixed rule
  ([rector-phpunit#862](https://github.com/rectorphp/rector-phpunit/pull/862)): `at($index)` is a call index, so all
  `at()` expectations of a mock collapse into one `exactly(n)` expectation, or none changes.

`EntityDocumentCreateMockToDirectNewRector` is deprecated in rector-phpunit, so it is not ported.
The other Rector packages are not ported yet.

| Rector package | Ported | Rules |
|---|---:|---:|
| core | 69 (17%) | 405 |
| symfony | 0 (0%) | 108 |
| doctrine | 0 (0%) | 58 |
| phpunit | 108 (100%) | 108 |
| downgrade-php | 0 (0%) | 97 |
| **total** | **177 (23%)** | **776** |

Rules counts only non-deprecated Rector rules, as reco counts them. The symfony, doctrine, phpunit and downgrade-php
counts are the rule sets bundled with Rector dev-main.

Every ported rule keeps the name of its reco rule and passes all of reco's test cases for it.

Known gap: reco rules can take a project-wide class registry. Rustor rules see only the classes of the current file for
now, so a parent or child class declared in another file is not taken into account.

Layout
------

- `src/rector.rs` - the `Rule` trait, `FileContext` and `Rector`, which applies an ordered set of rules to one file.
- `src/rule/<package>/` - the rules, one file per rule, e.g. `src/rule/phpunit/assert_not_operator.rs`.
- `src/rule/internal/` - analysis and edits shared by the rules: node walking, docblocks, types, PHPUnit calls and mocks.
- `src/classsignature.rs` - method signatures collected across the project, for rules that need a parent's signature.
- `src/cli/` - the `rustor` command, `src/set.rs` - the sets, `src/registry.rs` - builds the rules with project data.
- `src/testing.rs` - test helpers, `assert_rule(&rule, source, expected)`.

Development
-----------

The parser is a path dependency, checked out next to this repository.

```bash
cargo build
cargo test
```
