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

107 rustor rules are ports of Rector rules, all 107 of them from rector-phpunit. They cover 107 of the 109
non-deprecated rules in rector-phpunit (98%). `TestListenerToHooksRector`, which reco skips, is ported with the hook
signatures fixed: the listener's `Test $test` becomes the hook's `string $test`, and a listener whose methods read a
parameter the hook no longer passes is left alone. The other 2 are skipped, as in reco:
`EntityDocumentCreateMockToDirectNewRector` and `ReplaceAtMethodWithDesiredMatcherRector` - the latter maps the
invocation index of `at(N)` to a call count, so `at(0)` of a mock that is called becomes `never()`. The other Rector packages are not ported yet.

| Rector package | Ported | Rules |
|---|---:|---:|
| core | 0 (0%) | 405 |
| symfony | 0 (0%) | 108 |
| doctrine | 0 (0%) | 58 |
| phpunit | 107 (98%) | 109 |
| downgrade-php | 0 (0%) | 97 |
| **total** | **107 (14%)** | **777** |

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
- `src/testing.rs` - test helpers, `assert_rule(&rule, source, expected)`.

Development
-----------

The parser is a path dependency, checked out next to this repository.

```bash
cargo build
cargo test
```
