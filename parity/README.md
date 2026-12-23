# What is left to match Rector

The benchmark of the main [README](../README.md#speed), run again on laravel/framework `src/` (1761 files, commit
`344efc0`) with rustor `f405881` and Rector dev-main `cd8a20b`, both with the `rector.php` below. Rector runs with the
project's autoloader, as `vendor/bin/rector` does: without it, Rector sees no class of `vendor/` but those it ships.

| | Files |
|---|---:|
| changed by Rector | 1082 |
| changed by rustor | 1065 |
| same output as Rector | 675 |
| **[different](different): changed by both, not the same way** | **389** |
| **changed by Rector only, see [below](#changed-by-rector-only)** | **18** |
| **[rustor-only](rustor-only): changed by rustor only** | **1** |

Each `.diff` turns what rustor writes into what Rector writes: `-` is rustor, `+` is Rector.

## Changed by both or by rustor only

A file with several differences counts for each. "Only this" counts the files that match once it is fixed.

| Difference | Places | Files | Only this | |
|---|---:|---:|---:|---|
| return type missing | 377 | 215 | 142 | Rector adds a return type, rustor none: mostly types PHPStan infers |
| return type not in Rector | 233 | 83 | 34 | rustor adds a return type Rector does not, 210 of them Rector adds when run 3 more times |
| other return type | 37 | 19 | 10 | both add a type, not the same one, e.g. `true` and `bool` |
| parameters | 269 | 112 | 52 | a parameter type, or a promoted property, differs |
| docblock or body only | - | 65 | 65 | signatures are equal |

## Changed by Rector only

These diffs name the Rector rules behind them on the first line. A file is listed once, under its main cause.

| Directory | Files | Why rustor skips it |
|---|---:|---|
| [inferred-type](inferred-type) | 11 | The type comes from PHPStan inference: `apcu_*()`, `preg_match()`, `new $class`, static properties, call chains |
| [vendor-class](vendor-class) | 5 | The type comes from a class of `vendor/`: the `SUCCESS` and `FAILURE` constants of Symfony's `Command`, `Carbon` |
| [class-hierarchy](class-hierarchy) | 2 | A subclass below a class using the trait overrides the methods, or a parent class might already be `\Stringable` |

`class-hierarchy` is confirmed: removing the blocker makes rustor change each file. `inferred-type` and `vendor-class`
are read from the code, only partly tried.

### Rules

A file changed by several rules counts for each. `RemoveUselessReturnTagRector` mostly follows another rule: the tag is
useless only once the type is added.

| Rector rule | Files | Causes |
|---|---:|---|
| RemoveUselessReturnTagRector | 10 | inferred-type 5, vendor-class 5 |
| ReturnTypeFromStrictConstantReturnRector | 4 | vendor-class 4 |
| ReturnUnionTypeRector | 3 | inferred-type 3 |
| AddArrowFunctionReturnTypeRector | 2 | inferred-type 2 |
| ReturnTypeFromStrictNativeCallRector | 2 | inferred-type 2 |
| ReturnTypeFromStrictTypedCallRector | 2 | inferred-type 2 |
| BoolReturnTypeFromBooleanStrictReturnsRector | 1 | inferred-type 1 |
| NumericReturnTypeFromStrictReturnsRector | 1 | vendor-class 1 |
| RemoveAlwaysTrueIfConditionRector | 1 | inferred-type 1 |
| RemoveUnreachableStatementRector | 1 | inferred-type 1 |
| RemoveUselessUnionReturnDocblockRector | 1 | inferred-type 1 |
| ReturnTypeFromReturnDirectArrayRector | 1 | class-hierarchy 1 |
| ReturnTypeFromReturnNewRector | 1 | inferred-type 1 |
| StringableForToStringRector | 1 | class-hierarchy 1 |

## Reproduce

```bash
# rector.php: ->withPaths([__DIR__ . '/src'])->withPhpSets()->withPreparedSets(deadCode: true, typeDeclarations: true)
vendor/bin/rector process --no-progress-bar --output-format=json
# or Rector from a clone, with the project's autoloader
php ../rector-src/bin/rector process --autoload-file vendor/autoload.php --no-progress-bar --output-format=json

# in another copy of laravel, with the same rector.php
rustor run
```

Then compare the copies. `applied_rectors` in the JSON holds the rules of each file.
