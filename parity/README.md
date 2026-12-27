# What is left to match Rector

rustor `3dec0fe2` against Rector dev-main `1f0b1c7`, both with the `rector.php` below, on two projects:
symfony/symfony `src/` without `Tests/` (6841 files, commit `8acd3be9`) and laravel/framework `src/` (1761 files,
commit `344efc0`). Rector runs with the project's autoloader, see [Reproduce](#reproduce).

| | Symfony | Laravel |
|---|---:|---:|
| changed by Rector | 2297 | 1081 |
| changed by rustor | 2257 | 1076 |
| same output as Rector | 2132 | 906 |
| **changed by both, not the same way** | **119** | **[169](different)** |
| **changed by Rector only, see [below](#changed-by-rector-only)** | **27** | **[6](rector-only)** |
| **changed by rustor only** | **1** | **[1](rustor-only)** |

The diffs here are Laravel's. Each `.diff` turns what rustor writes into what Rector writes: `-` is rustor, `+` is
Rector. The one Laravel file only rustor changes, [Eloquent/Builder](rustor-only/Database/Eloquent/Builder.php.diff),
is one Rector failed on with a syntax error, so it left the file as it was.

## Excluded on purpose

Some rules of rustor are smarter than Rector's, see "Rector parity" in the main [README](../README.md#rector-parity).
Their differences are no bugs to fix. A file counts under each rule that differs in it.

| Rector rule | What rustor does | Symfony files | Laravel files | Counted |
|---|---|---:|---:|---|
| `ReadOnlyPropertyRector` | keeps a property writable that reflection or a bound closure may write | 54 | 2 | no |
| `ReadOnlyClassRector` | skips a class using a trait or writing a property it does not declare | 15 | 0 | no |
| `AddVoidReturnTypeWhereNoReturnRector` | adds no `void` when an override in a child class returns a value | 0 | 3 | as different |
| `RemoveUnusedPublicMethodParameterRector` | removed: Rector deprecated it, Rector `1f0b1c7` still ran it | 12 | 0 | as different, Rector only |

`scripts/parity.py` drops the `readonly` differences before comparing: 58 Symfony files above count as the same only
because of it. It still counts the other two rules, so take them off the table to see what is left:

- `void`: Laravel's [TagSet::flushTag()](different/Cache/TagSet.php.diff) and
  [JsonResource::wrap()](different/Http/Resources/Json/JsonResource.php.diff) differ in nothing else, and the scheduling
  [Event::run()](different/Console/Scheduling/Event.php.diff) in one more docblock.
- Unused parameters: all 12 Symfony files differ in nothing else, 6 changed by both, as the casters of `VarDumper`,
  and 6 changed by Rector only.

Without them, Symfony has 2138 files the same, 113 different and 21 changed by Rector only, and Laravel 908 the same
and 167 different.

## Changed by both or by rustor only

A file with several differences counts for each. "Only this" counts the files that match once it is fixed.

| Difference | Symfony files | Only this | Laravel files | Only this | |
|---|---:|---:|---:|---:|---|
| return type missing | 24 | 16 | 112 | 96 | Rector adds a return type, rustor none |
| return type not in Rector | 2 | 0 | 6 | 4 | rustor adds a return type Rector does not |
| other return type | 8 | 6 | 8 | 7 | both add a type, not the same one, e.g. `true` and `bool` |
| parameters | 48 | 36 | 43 | 27 | a parameter type, or a promoted property, differs |
| docblock or body only | 50 | 50 | 19 | 19 | signatures are equal |

Return types count methods, closures and arrow functions alike.

## Changed by Rector only

The diffs name the Rector rules behind them on the first line. A file changed by several rules counts for each.

| Rector rule | Symfony files | Laravel files |
|---|---:|---:|
| RemoveUnusedPublicMethodParameterRector | 6 | 0 |
| ClosureReturnTypeRector | 4 | 0 |
| RemoveUselessReturnTagRector | 0 | 4 |
| AddArrowFunctionReturnTypeRector | 3 | 0 |
| NarrowWideUnionReturnTypeRector | 3 | 0 |
| ClassPropertyAssignToConstructorPromotionRector | 2 | 0 |
| RemoveUselessVarTagRector | 2 | 0 |
| ReturnTypeFromStrictTypedCallRector | 0 | 2 |
| TernaryToNullsafeCoalesceRector | 2 | 0 |
| ReturnUnionTypeRector | 1 | 1 |
| AddArrayFunctionClosureParamTypeRector | 1 | 0 |
| ForeachToArrayAnyRector | 1 | 0 |
| NumericReturnTypeFromStrictReturnsRector | 0 | 1 |
| RecastingRemovalRector | 1 | 0 |
| RemoveAlwaysTrueIfConditionRector | 1 | 0 |
| RemoveDeadCatchRector | 1 | 0 |
| RemoveParentCallWithoutParentRector | 1 | 0 |
| RemoveUnusedForeachKeyRector | 1 | 0 |
| RemoveUselessUnionReturnDocblockRector | 1 | 0 |
| ReturnTypeFromReturnNewRector | 0 | 1 |
| ReturnTypeFromStrictNativeCallRector | 0 | 1 |

`RemoveUselessReturnTagRector` follows another rule: the tag is useless only once the type is added.

## Reproduce

Three git copies of each project, after `composer install` and with this `rector.php`. The Symfony one also has
`->withSkip(['*/Tests/*'])`:

```php
return RectorConfig::configure()
    ->withPaths([__DIR__ . '/src'])
    ->withPhpSets()
    ->withPreparedSets(deadCode: true, typeDeclarations: true);
```

Rector is `rector/rector:dev-main` in its own directory, `../rector`. It needs `--autoload-file vendor/autoload.php`:
the projects' `vendor/` hold `rector/rector`, so `bin/rector` does not load the project's autoloader by itself.

```bash
# in the "rector" copy
php -d memory_limit=-1 ../rector/vendor/bin/rector process --autoload-file vendor/autoload.php --no-progress-bar \
    --clear-cache --output-format=json > ../rector.json

# in the "rustor" copy
rustor run

scripts/parity.py laravel rector rustor --json rector.json --write parity
```
