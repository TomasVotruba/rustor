# What is left to match Rector

rustor `3dec0fe2` against Rector dev-main `1f0b1c7`, both with the `rector.php` below, on two projects:
symfony/symfony `src/` without `Tests/` (6841 files, commit `8acd3be9`) and laravel/framework `src/` (1761 files,
commit `344efc0`). Rector runs with the project's autoloader and without its deprecated rules, see
[Reproduce](#reproduce).

| | Symfony | Laravel |
|---|---:|---:|
| changed by Rector | 2291 | 1081 |
| changed by rustor | 2257 | 1076 |
| same output as Rector | 2138 | 908 |
| **changed by both, not the same way** | **113** | **[168](different)** |
| **changed by Rector only, see [below](#changed-by-rector-only)** | **21** | **[5](rector-only)** |
| **changed by rustor only** | **1** | **0** |

The diffs here are Laravel's. Each `.diff` turns what rustor writes into what Rector writes: `-` is rustor, `+` is
Rector.

Rector's numbers move from run to run: its parallel workers read files that other workers already changed, so a type
taken from another method is there in one run and not in the next. Two Laravel runs differ in about 5 files.

## Excluded on purpose

Rector's deprecated rules do not count: rustor does not port them, and Rector drops them from its sets. The Rector run
skips all 20 of them, listed in [Reproduce](#reproduce). Of these, only `RemoveUnusedPublicMethodParameterRector` ran
on the two projects, as Rector `1f0b1c7` still has it in the dead code level: it removed parameters in 12 Symfony files.

Some rules of rustor are smarter than Rector's, see "Rector parity" in the main [README](../README.md#rector-parity).
Their differences are no bugs to fix. A file counts under each rule that differs in it.

| Rector rule | What rustor does | Symfony files | Laravel files | Counted |
|---|---|---:|---:|---|
| `ReadOnlyPropertyRector` | keeps a property writable that reflection or a bound closure may write | 54 | 2 | no |
| `ReadOnlyClassRector` | skips a class using a trait or writing a property it does not declare | 15 | 0 | no |
| `AddVoidReturnTypeWhereNoReturnRector` | adds no `void` when an override in a child class returns a value | 0 | 3 | as different |

`scripts/parity.py` drops the `readonly` differences before comparing: 58 Symfony files above count as the same only
because of it. It still counts the `void` ones: Laravel's [TagSet::flushTag()](different/Cache/TagSet.php.diff) and
[JsonResource::wrap()](different/Http/Resources/Json/JsonResource.php.diff) differ in nothing else, and the scheduling
[Event::run()](different/Console/Scheduling/Event.php.diff) in one more docblock. Without them, Laravel has 910 files
the same and 166 different.

## Changed by both or by rustor only

A file with several differences counts for each. "Only this" counts the files that match once it is fixed.

| Difference | Symfony files | Only this | Laravel files | Only this | |
|---|---:|---:|---:|---:|---|
| return type missing | 24 | 16 | 111 | 95 | Rector adds a return type, rustor none |
| return type not in Rector | 2 | 0 | 5 | 4 | rustor adds a return type Rector does not |
| other return type | 8 | 6 | 8 | 7 | both add a type, not the same one, e.g. `true` and `bool` |
| parameters | 42 | 30 | 42 | 27 | a parameter type, or a promoted property, differs |
| docblock or body only | 50 | 50 | 19 | 19 | signatures are equal |

Return types count methods, closures and arrow functions alike.

## Changed by Rector only

The diffs name the Rector rules behind them on the first line. A file changed by several rules counts for each.

| Rector rule | Symfony files | Laravel files |
|---|---:|---:|
| ClosureReturnTypeRector | 4 | 0 |
| AddArrowFunctionReturnTypeRector | 3 | 0 |
| NarrowWideUnionReturnTypeRector | 3 | 0 |
| RemoveUselessReturnTagRector | 0 | 3 |
| ClassPropertyAssignToConstructorPromotionRector | 2 | 0 |
| RemoveUselessVarTagRector | 2 | 0 |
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
| ReturnTypeFromStrictTypedCallRector | 0 | 1 |

`RemoveUselessReturnTagRector` follows another rule: the tag is useless only once the type is added.

## Reproduce

Three git copies of each project, after `composer install` and with this `rector.php`. The Symfony one also skips
`'*/Tests/*'`. The skipped rules are every rule of Rector and its extensions that implements `DeprecatedInterface`:

```php
return RectorConfig::configure()
    ->withPaths([__DIR__ . '/src'])
    ->withSkip([
        \Rector\CodeQuality\Rector\ClassMethod\LocallyCalledStaticMethodToNonStaticRector::class,
        \Rector\Codeception\Rector\ClassMethod\DataProviderAnnotationToCodeceptionAttributeRector::class,
        \Rector\CodingStyle\Rector\Catch_\CatchExceptionNameMatchingTypeRector::class,
        \Rector\CodingStyle\Rector\ClassLike\NewlineBetweenClassLikeStmtsRector::class,
        \Rector\CodingStyle\Rector\ClassMethod\NewlineBeforeNewAssignSetRector::class,
        \Rector\CodingStyle\Rector\Stmt\NewlineAfterStatementRector::class,
        \Rector\DeadCode\Rector\ClassMethod\RemoveUnusedPublicMethodParameterRector::class,
        \Rector\DeadCode\Rector\MethodCall\RemoveNullArgOnNullDefaultParamRector::class,
        \Rector\DeadCode\Rector\MethodCall\RemoveNullNamedArgOnNullDefaultParamRector::class,
        \Rector\DowngradePhp72\Rector\ClassMethod\DowngradeParameterTypeWideningRector::class,
        \Rector\PHPUnit\CodeQuality\Rector\ClassMethod\EntityDocumentCreateMockToDirectNewRector::class,
        \Rector\PHPUnit\CodeQuality\Rector\MethodCall\AssertEqualsOrAssertSameFloatParameterToSpecificMethodsTypeRector::class,
        \Rector\PHPUnit\CodeQuality\Rector\MethodCall\StringCastAssertStringContainsStringRector::class,
        \Rector\Php73\Rector\String_\SensitiveHereNowDocRector::class,
        \Rector\Php84\Rector\MethodCall\NewMethodCallWithoutParenthesesRector::class,
        \Rector\Renaming\Rector\String_\RenameStringRector::class,
        \Rector\Transform\Rector\Attribute\AttributeKeyToClassConstFetchRector::class,
        \Rector\Transform\Rector\ClassMethod\WrapReturnRector::class,
        \Rector\Transform\Rector\FuncCall\FuncCallToConstFetchRector::class,
        \Rector\Transform\Rector\StaticCall\StaticCallToNewRector::class,
    ])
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
