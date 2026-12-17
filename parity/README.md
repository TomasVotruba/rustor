# What is left to match Rector

The benchmark of the main [README](../README.md#speed), run again on laravel/framework `src/` (1761 files, commit
`344efc0`) with rustor #252 and Rector dev-main `db2ce40`, both with the `rector.php` below:

| | Files |
|---|---:|
| changed by Rector | 1070 |
| changed by rustor | 1042 |
| same output as Rector | 497 |
| **[different](different): changed by both, not the same way** | **533** |
| **changed by Rector only, see [below](#changed-by-rector-only)** | **40** |
| **[rustor-only](rustor-only): changed by rustor only** | **12** |

Each `.diff` turns what rustor writes into what Rector writes: `-` is rustor, `+` is Rector.

## Changed by both or by rustor only

A file with several differences counts for each. "Only this" counts the files that match once it is fixed.

| Difference | Places | Files | Only this | |
|---|---:|---:|---:|---|
| class name written short | 375 | 139 | 50 | rustor writes `View` when the file imports it, Rector `\Illuminate\View\View` |
| return type missing | 845 | 310 | 133 | Rector adds a return type, rustor none: mostly types PHPStan infers |
| return type not in Rector | 432 | 150 | 57 | rustor adds a return type Rector does not |
| other return type | 83 | 40 | 6 | both add a type, not the same one, e.g. `true` and `bool` |
| parameters | 375 | 188 | 52 | a parameter type, or a promoted property, differs |
| docblock or body only | - | 26 | 26 | signatures are equal |

## Changed by Rector only

These diffs name the Rector rules behind them on the first line. A file is listed once, under its main cause.

| Directory | Files | Why rustor skips it |
|---|---:|---|
| [inferred-type](inferred-type) | 25 | The type comes from PHPStan inference: `call_user_func()`, `json_decode()`, `preg_*()`, call chains |
| [constructor-promotion](constructor-promotion) | 8 | All or nothing: one property or statement that does not fit stops the promotion of the others |
| [class-hierarchy](class-hierarchy) | 7 | A native or vendor parent, a used trait or an anonymous subclass makes the hierarchy unproven |

`constructor-promotion` and `class-hierarchy` are confirmed: removing the blocker makes rustor change each
file. `inferred-type` is read from the code, only partly tried.

### Rules

A file changed by several rules counts for each. `RemoveUselessReturnTagRector` mostly follows another rule: the tag is
useless only once the type is added.

| Rector rule | Files | Causes |
|---|---:|---|
| RemoveUselessReturnTagRector | 18 | inferred-type 13, class-hierarchy 5 |
| ClassPropertyAssignToConstructorPromotionRector | 8 | constructor-promotion 8 |
| ReturnTypeFromStrictTypedCallRector | 8 | inferred-type 8 |
| AddArrowFunctionReturnTypeRector | 5 | inferred-type 5 |
| ReturnTypeFromReturnNewRector | 5 | class-hierarchy 4, inferred-type 1 |
| ReturnTypeFromStrictNativeCallRector | 4 | inferred-type 3, class-hierarchy 1 |
| ReturnUnionTypeRector | 3 | inferred-type 3 |
| BoolReturnTypeFromBooleanStrictReturnsRector | 2 | inferred-type 1, class-hierarchy 1 |
| KnownMagicClassMethodTypeRector | 2 | class-hierarchy 2 |
| RemoveUselessParamTagRector | 2 | class-hierarchy 2 |
| ReturnNullableTypeRector | 2 | inferred-type 2 |
| AddArrayFunctionClosureParamTypeRector | 1 | inferred-type 1 |
| ClosureReturnTypeRector | 1 | class-hierarchy 1 |
| NumericReturnTypeFromStrictReturnsRector | 1 | inferred-type 1 |
| RemoveAlwaysTrueIfConditionRector | 1 | inferred-type 1 |
| RemoveUnreachableStatementRector | 1 | inferred-type 1 |
| RemoveUselessUnionReturnDocblockRector | 1 | inferred-type 1 |
| ReturnTypeFromStrictFluentReturnRector | 1 | class-hierarchy 1 |
| ReturnTypeFromStrictTernaryRector | 1 | inferred-type 1 |
| StringReturnTypeFromStrictStringReturnsRector | 1 | inferred-type 1 |
| StringableForToStringRector | 1 | class-hierarchy 1 |

## Reproduce

```bash
# rector.php: ->withPaths([__DIR__ . '/src'])->withPhpSets()->withPreparedSets(deadCode: true, typeDeclarations: true)
vendor/bin/rector process --no-progress-bar --output-format=json

# in another copy of laravel, with the same rector.php
rustor run --no-import-names
```

Then compare the copies. `applied_rectors` in the JSON holds the rules of each file.
