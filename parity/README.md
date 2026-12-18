# What is left to match Rector

The benchmark of the main [README](../README.md#speed), run again on laravel/framework `src/` (1761 files, commit
`344efc0`) with rustor `c881952` and Rector dev-main `09b8e23`, both with the `rector.php` below:

| | Files |
|---|---:|
| changed by Rector | 1069 |
| changed by rustor | 1050 |
| same output as Rector | 573 |
| **[different](different): changed by both, not the same way** | **464** |
| **changed by Rector only, see [below](#changed-by-rector-only)** | **32** |
| **[rustor-only](rustor-only): changed by rustor only** | **13** |

Each `.diff` turns what rustor writes into what Rector writes: `-` is rustor, `+` is Rector.

## Changed by both or by rustor only

A file with several differences counts for each. "Only this" counts the files that match once it is fixed.

| Difference | Places | Files | Only this | |
|---|---:|---:|---:|---|
| return type missing | 601 | 265 | 144 | Rector adds a return type, rustor none: mostly types PHPStan infers |
| return type not in Rector | 369 | 140 | 67 | rustor adds a return type Rector does not, 201 of them Rector adds when run 3 more times |
| other return type | 54 | 31 | 8 | both add a type, not the same one, e.g. `true` and `bool` |
| parameters | 328 | 139 | 63 | a parameter type, or a promoted property, differs |
| docblock or body only | - | 60 | 60 | signatures are equal |

## Changed by Rector only

These diffs name the Rector rules behind them on the first line. A file is listed once, under its main cause.

| Directory | Files | Why rustor skips it |
|---|---:|---|
| [inferred-type](inferred-type) | 20 | The type comes from PHPStan inference: `call_user_func()`, `json_decode()`, `preg_*()`, call chains |
| [constructor-promotion](constructor-promotion) | 9 | All or nothing: one property or statement that does not fit stops the promotion of the others |
| [class-hierarchy](class-hierarchy) | 3 | A subclass overrides the methods, anonymous or below a class using the trait, or a parent class might already be `\Stringable` |

`constructor-promotion` and `class-hierarchy` are confirmed: removing the blocker makes rustor change each
file. `inferred-type` is read from the code, only partly tried.

### Rules

A file changed by several rules counts for each. `RemoveUselessReturnTagRector` mostly follows another rule: the tag is
useless only once the type is added.

| Rector rule | Files | Causes |
|---|---:|---|
| RemoveUselessReturnTagRector | 12 | inferred-type 11, class-hierarchy 1 |
| ClassPropertyAssignToConstructorPromotionRector | 9 | constructor-promotion 9 |
| ReturnTypeFromStrictTypedCallRector | 6 | inferred-type 6 |
| AddArrowFunctionReturnTypeRector | 5 | inferred-type 5 |
| ReturnUnionTypeRector | 3 | inferred-type 3 |
| BoolReturnTypeFromBooleanStrictReturnsRector | 2 | class-hierarchy 1, inferred-type 1 |
| ReturnTypeFromReturnNewRector | 2 | class-hierarchy 1, inferred-type 1 |
| ReturnTypeFromStrictNativeCallRector | 2 | inferred-type 2 |
| AddArrayFunctionClosureParamTypeRector | 1 | inferred-type 1 |
| ClosureReturnTypeRector | 1 | class-hierarchy 1 |
| NumericReturnTypeFromStrictReturnsRector | 1 | inferred-type 1 |
| RemoveAlwaysTrueIfConditionRector | 1 | inferred-type 1 |
| RemoveUnreachableStatementRector | 1 | inferred-type 1 |
| RemoveUselessUnionReturnDocblockRector | 1 | inferred-type 1 |
| ReturnTypeFromReturnDirectArrayRector | 1 | class-hierarchy 1 |
| ReturnTypeFromStrictFluentReturnRector | 1 | class-hierarchy 1 |
| ReturnTypeFromStrictTernaryRector | 1 | inferred-type 1 |
| StringReturnTypeFromStrictStringReturnsRector | 1 | inferred-type 1 |
| StringableForToStringRector | 1 | class-hierarchy 1 |

## Reproduce

```bash
# rector.php: ->withPaths([__DIR__ . '/src'])->withPhpSets()->withPreparedSets(deadCode: true, typeDeclarations: true)
vendor/bin/rector process --no-progress-bar --output-format=json

# in another copy of laravel, with the same rector.php
rustor run
```

Then compare the copies. `applied_rectors` in the JSON holds the rules of each file.
