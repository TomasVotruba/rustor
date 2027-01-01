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

# run the project's rector.php, like vendor/bin/rector process
target/release/rustor run
target/release/rustor run --dry-run

# the same rules on other paths
target/release/rustor run --dry-run tests

# without rector.php, print the diff, change nothing
target/release/rustor run --set phpunit-code-quality --dry-run tests

# list the rules that would apply and how many files each changes, most first, no diff
target/release/rustor run --set phpunit --dry-run --table tests

# rewrite the files
target/release/rustor run --set phpunit-code-quality --set phpunit-narrow-asserts tests

# single rules
target/release/rustor run --rule data-provider-annotation-to-attribute --dry-run tests

# rules ported from a Rector rule, named as its class or in dashes
target/release/rustor run --rule AddVoidReturnTypeWhereNoReturnRector --dry-run src
target/release/rustor run --rule add-void-return-type-where-no-return --dry-run src
```

Directories are walked for `*.php` files, `vendor` directories and paths ignored by `.gitignore` files and
`.git/info/exclude` are skipped, also outside a git repository. A file given directly is always processed. The diff goes
to stdout, the summary goes to stderr: changed files, per-rule counts and files that do not parse.

When a rule asks for a class the paths do not declare, e.g. a parent from `vendor/`, its file is found through
Composer's `vendor/composer/autoload_classmap.php` and `autoload_psr4.php`, and only its signatures are read, once per
run. Files in `vendor/` are never changed. Without the autoload maps nothing is read.

Sets are exactly Rector's, with the same rules: those of rector-src (`dead-code`, `code-quality`, `type-declaration`,
`php52` to `php86`, `php-version-based`...) and of its extensions (`phpunit-code-quality`, `symfony-code-quality`,
`doctrine-code-quality`, `downgrade-php86` to `downgrade-php72`...), named by their config file. CI fails when they
drift, see `scripts/compare_sets.py`. Repeat `--set` or `--rule` to combine them.

`--rule` takes a rustor rule or a Rector rule, as its class, short or fully qualified, or as the class without
"Rector" in dashes. A Rector rule runs all its rustor ports, e.g. `AddVoidReturnTypeWhereNoReturnRector` runs
`add-private-method-void-return-type`, `add-protected-method-void-return-type` and
`add-public-method-void-return-type`. `scripts/rector-classes.txt` maps Rector classes to rustor rules, and a test
fails when a rule is in neither that file nor the short list of rules with no Rector counterpart.

The PHP version comes from `require.php` in the project's `composer.json`, the nearest one above the first path: its
lowest version, e.g. `8.2` for `>=8.2` or `7.4` for `^7.4 || ^8.0`. A rule that needs a newer PHP does nothing, so
`--set php-version-based` on a PHP 8.2 project skips `#[\Override]` on properties (8.5) or `new Foo()->bar()` (8.4). Without
`require.php` the version is not restricted. Downgrade rules are not gated.

Rules bound to a package version, e.g. `symfony/uid >=8.1`, run only when the project has it, also with `--set` and
`--rule`. An application counts with the versions of `vendor/composer/installed.json`, a library (any `type` but
`project`, a missing one too) with the lowest ones its `composer.json` allows. Without `installed.json`, `--set` and
`--rule` are not restricted.

`--set` also runs the rules a set configures, e.g. the method renames of `phpunit-composer-based`, those bound to a package
version only with `installed.json`.

`dead-code` removes docblock tags the native types already say: `remove-useless-param-tag`,
`remove-useless-return-tag` and `remove-useless-var-tag`, as Rector's rules do. `--rule remove-redundant-tags` is reco's
variant for `@param` and `@return`.

Names the rules add, like `#[\PHPUnit\Framework\Attributes\DataProvider('items')]`, are imported with a `use` when the
project prefers imports: its coding standard enforces them (PHP-CS-Fixer or Pint `fully_qualified_strict_types` with
`import_symbols`, Slevomat `ReferenceUsedNamesOnly`), or its files import classes of that namespace more often than they
write them fully qualified - for a namespace no file uses, its nearest parent decides. A clashing short name keeps the
name fully qualified. `--import-names` and `--no-import-names` override the detection. Whatever the preference, an added
name the file already imports is written with its imported short name or alias, and a class of the file's own namespace
with its short name, unless an import clashes. This covers names in code, in added types like `function (): ?Photo` and
in new docblocks.

With the rules of `rector.php`, names follow its `withImportNames()` instead: without it an added name is imported in a
file that imports classes already, in A-Z order, and stays fully qualified in any other, as Rector writes it.

Configuration
-------------

Without `--set` and `--rule`, rustor runs the `rector.php` (or `rector.dist.php`) of the working directory, as
`RectorConfig::configure()` or as a closure. With `--set` or `--rule` only those run, and paths are required. These
calls are read, with the meaning they have in Rector dev-main:

- files: `withPaths()`, `withRootFiles()`, `withSkip()`, `withSkipPath()`
- rules: `withRules()`, `withSets()`, `withPreparedSets()`, `withPhpSets()`, `withAttributesSets()`,
  `withDowngradeSets()`, `withComposerBased()`
- levels: `withTypeCoverageLevel()`, `withTypeCoverageDocblockLevel()`, `withDeadCodeLevel()`,
  `withCodeQualityLevel()`, `withCodingStyleLevel()`, `withPhpLevel()`
- `withPhpVersion()` and `withImportNames()`: as Rector's post rectors, names are imported and unused imports removed
  in every file after the rules, a class under a `partialImports` namespace is written under that namespace
- `withTreatClassesAsFinal()`: every class that is not abstract counts as final
- in a closure: `paths()`, `skip()`, `rule()`, `rules()`, `sets()`, `phpVersion()`, `importNames()`,
  `importShortClasses()`, `removeUnusedImports()`, `treatClassesAsFinal()`

Any other call that changes the result, a rule rustor has no port of, or an argument rustor cannot
read gives a `warning: rector.php: ...` line. Rules bound to a package version run only when
`vendor/composer/installed.json` has that version. `scripts/generate_rector_config_data.py` updates the levels,
package versions and sets of configured rules from Rector.

With `--set` or `--rule`, the skips of the project's `rector.php` still apply, as Rector reads them: `withSkip()`,
`skip()` and `withSkipPath()` with rule classes, rules scoped to paths, and paths or `*` patterns. The config is never
run, only literals, `__DIR__`, concatenation, constants, `X::class`, arrays, `array_fill_keys()` and variables holding
them, a `foreach` over one included.

Configurable rules, like `RenameClassRector`, take their configuration from the same `rector.php`, both
`->withConfiguredRule()` and `$rectorConfig->ruleWithConfiguration()`:

```php
return RectorConfig::configure()
    ->withConfiguredRule(RenameMethodRector::class, [
        new MethodCallRename('App\SomeClass', 'oldMethod', 'newMethod'),
    ]);
```

```bash
target/release/rustor run --rule RenameMethodRector --dry-run src
```

All 25 configurable Rector rules run this way, and a run of the whole `rector.php` includes the ones it configures.
Configurations of one rule are merged, as in Rector. The file is read, not run: next to the values above also numbers, `true`, `false`, `null`, the constants and value objects of these rules
and PHPStan types. A configuration rustor cannot read, e.g. from a function call, under an `if` or bound to a package
version, is an error, never applied in part. So is a rule that needs configuration and has none. Sets run their rules
without it, unless `--rule` names the rule too. A run of the whole `rector.php` warns about a rule it cannot run as
configured and runs the others.

Only `rector.php` itself is read, rules configured in a file it loads with `import()`, `sets()` or `withSets()` are
not, and a file that is not a set of Rector gets a warning. The PHP sets, the PHPUnit annotation set and the
composer-based sets of PHPUnit, Symfony, Twig and Doctrine run the rules they configure too, each for the PHP version
or the installed package version it is bound to. The other sets of Rector that configure rules run without them, with
a warning.

Why the changes are safe
------------------------

Every rule refuses to guess, exactly like reco:

- **Requires unanimous evidence.** One call that does not match, one argument of an unknown type - the rule leaves the
  code exactly as it was.
- **Only narrows, never widens.** When the type is not certain, the code is skipped.
- **Respects your PHP version.** A rule that needs PHP 8.0 attributes does nothing on an older target.
- **Preserves formatting.** Nodes are rewritten in place. Comments, whitespace and indentation survive.

Speed
-----

[laravel/framework](https://github.com/laravel/framework) `src/` (1761 files, commit `344efc0`), type declarations,
dead code and PHP upgrades, dry run, median of 3 runs on a 24-thread AMD Ryzen AI 9 HX 370:

| Tool | Time | Peak memory | Files changed |
|---|---:|---:|---:|
| Rector dev-main (`2cdf7d4`) | 24.4 s | 426 MB per process | 1069 |
| reco (`4feeef77f`) | 8.3 s | 3.91 GB | 844 |
| **rustor** (`668c174`) | **1.5 s** | **126 MB** | 966 |

Rustor is ~16x faster than Rector and ~5.5x faster than reco. Rector runs parallel worker processes, and its memory is
the largest one of them, not their sum. Rustor has Rector's sets, the difference in changed files is yet to be closed.
Reco's sets hold different rules, so its file count is not comparable.

```bash
# rector.php: ->withPhpSets()->withPreparedSets(deadCode: true, typeDeclarations: true)
vendor/bin/rector process --dry-run --clear-cache

reco run --dry-run --set types,dead-code,php src

rustor run --dry-run --set type-declaration --set dead-code --set php-version-based src
```

Every pull request is benchmarked against its base on the same laravel commit: the job fails when the median CPU time
grows over 15% or peak memory over 20%. To compare two builds locally:

```bash
scripts/bench.py <base-binary> <head-binary> <laravel-checkout> --runs 5
```

Size
----

What one install puts on disk, on Linux x86-64:

| Tool | Size |
|---|---:|
| Rector dev-main (`c47130a`), `vendor/` with `rector/rector` and `phpstan/phpstan` | 107.4 MB |
| reco (`0bfe08d`), `go build ./cmd/reco` | 56.3 MB |
| **rustor** (`06f8066`), `cargo build --release` | **20.8 MB** |

Rustor is ~5x smaller than Rector and ~2.7x smaller than reco, a single binary with no PHP or other runtime needed.

Rector parity
-------------

Rustor ports all 876 of reco's rules (100%), see [PARITY.md](PARITY.md) for the sets still to port. Counted against
Rector, the ported rules cover all 857 non-deprecated Rector rules (100%):

| Rector package | Ported | Rules |
|---|---:|---:|
| core | 405 (100%) | 405 |
| symfony | 144 (100%) | 144 |
| doctrine | 83 (100%) | 83 |
| phpunit | 108 (100%) | 108 |
| downgrade-php | 97 (100%) | 97 |
| pest | 20 (100%) | 20 |
| **total** | **857 (100%)** | **857** |

Rules counts only non-deprecated Rector rules, as reco counts them. The symfony, doctrine, phpunit, downgrade-php and
pest counts are the rule sets bundled with Rector dev-main.

Two phpunit rules differ from Rector on purpose, as in reco:

- `TestListenerToHooksRector` is ported with the hook signatures fixed: the listener's `Test $test` becomes the hook's
  `string $test`, and a listener whose methods read a parameter the hook no longer passes is left alone.
- `ReplaceAtMethodWithDesiredMatcherRector` follows the fixed rule
  ([rector-phpunit#862](https://github.com/rectorphp/rector-phpunit/pull/862)): `at($index)` is a call index, so all
  `at()` expectations of a mock collapse into one `exactly(n)` expectation, or none changes.

A third one differs in rustor only: `AssertEmptyNullableObjectToAssertInstanceofRector` drops the `assertNotNull()` when
the next statement already is the same `assertInstanceOf()`, where Rector writes that assert twice.

Four core rules are smarter than Rector's on purpose, so do not compare their output with Rector or change them to match:

- `ReadOnlyPropertyRector` (`add-readonly-private-property`) keeps a property writable when reflection or a bound closure
  anywhere in the project may write it. Rector has no such check and adds `readonly`, so that write then fails with
  "Cannot modify readonly property". A call naming its class with `X::class` keeps only the property of that class
  writable, any other call every property of that name. `scripts/parity.py` counts no `readonly` difference of a private
  property, in either direction.
- `ReadOnlyClassRector` (`readonly-class`) also declines a class using a trait that declares a property, reaches one the
  class does not declare, or cannot be read. `scripts/parity.py` counts no class
  only one of them makes readonly, nor the member `readonly` that class modifier drops.
- `AddVoidReturnTypeWhereNoReturnRector` (`add-public-method-void-return-type`) reads the child classes too. It adds no
  `void` when an override in a child class returns a value, as PHP then fails with "Declaration of B::run() must be
  compatible with A::run(): void". Rector reads the parents only and adds it, e.g. to `TagSet::flushTag()` of Laravel.
  Ignore these differences: `scripts/parity.py` still counts them as a missing return type.
- `RemoveUnusedForeachKeyRector` (`remove-unused-foreach-key`) keeps a key the function binds by reference: a
  `&$key`, a by-reference parameter, `global`, `static`, or an argument a native function or method takes by reference,
  such as `PDOStatement::bindParam()`. Rector drops such a key when only code before the loop mentions it, so the loop
  no longer writes the value the reference reads, as in `PdoTrait::doSave()` of Symfony.

`entity-document-create-mock-to-direct-new` is ported from reco, but its Rector rule is deprecated, so it does not count
above.

Every ported rule keeps the name of its reco rule and passes all of reco's test cases for it.

Layout
------

- `crates/rustor-base/` - `rector.rs` with the `Rule` trait, `FileContext` and `Rector`, which applies an ordered set
  of rules to one file; `classsignature.rs`, method signatures collected across the project; `testing.rs`, test helpers
  like `assert_rule(&rule, source, expected)`; and `rule/internal/`, analysis and edits shared by the rules: node
  walking, docblocks, types, PHPUnit calls and mocks.
- `crates/rustor-<package>/` - the rules of one set, one file per rule, e.g.
  `crates/rustor-phpunit/src/assert_not_operator.rs`. Each set is its own crate, so a change rebuilds only that set.
  The Rector core rules are split by Rector package: type-declaration, code-quality, dead-code, coding-style, php
  and carbon.
- `src/cli/` - the `rustor` command, `src/set.rs` - the sets, `src/registry.rs` - builds the rules with project data.

Development
-----------

The parser is a path dependency, checked out next to this repository.

```bash
cargo build
cargo test --workspace
```

License
-------

Proprietary, all rights reserved, see [LICENSE](LICENSE). Want to use it on your personal or company projects?
I'm open to private licensing, contact me at [tomas@getrector.com](mailto:tomas@getrector.com). Running it as a hosted
service (SaaS) is not licensed.

Notices of the ported projects are in [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md).
